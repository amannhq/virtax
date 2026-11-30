use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use virtax_pool::{Config, PoolVolume, Target};

const SUBSYSTEM: &str = "nqn.2024-08.com.vastdata:67d8742a-30d3-5c08-80df-405e43fae9a3:storage-test-32715:storage-test-32715-block";
const HOST_NQN: &str = "nqn.2014-08.sh.latitude:id:sv-ogXka9ZxM0JdB";

#[derive(Parser)]
#[command(
    about = "Identify a pool's target and measure a pool volume with virtax's own NVMe over TCP client"
)]
struct Cli {
    #[command(flatten)]
    target: TargetArgs,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone)]
struct TargetArgs {
    #[arg(long, global = true, default_value = "10.248.213.180")]
    addr: Ipv4Addr,
    #[arg(long, global = true, default_value_t = 4420)]
    port: u16,
    #[arg(
        long,
        global = true,
        default_value_t = 16,
        help = "paths to use, counting up from --addr"
    )]
    paths: u8,
    #[arg(long, global = true, default_value = SUBSYSTEM)]
    subsystem: String,
    #[arg(long, global = true, default_value = HOST_NQN)]
    host_nqn: String,
    #[arg(long, global = true)]
    host_id: Option<String>,
    #[arg(long, global = true, default_value_t = 10, help = "seconds")]
    timeout: u64,
}

const MOST_SECONDS: f64 = 10.0;
const MOST_BYTES: u64 = 16 << 30;

#[derive(Subcommand)]
enum Command {
    Identify {
        #[arg(long, help = "only the first this many paths")]
        only: Option<usize>,
    },
    Bench {
        #[arg(long)]
        nguid: String,
        #[arg(long, value_enum)]
        op: Op,
        #[arg(long, value_parser = size)]
        bs: u64,
        #[arg(long, default_value_t = 4)]
        connections: usize,
        #[arg(long, default_value_t = 64, help = "commands kept outstanding")]
        depth: usize,
        #[arg(
            long,
            default_value_t = 3.0,
            help = "at most 10 without --over-the-limit"
        )]
        seconds: f64,
        #[arg(long, value_parser = size, help = "first byte of the area used")]
        area: u64,
        #[arg(long, value_parser = size)]
        area_len: u64,
        #[arg(
            long,
            value_parser = size,
            default_value = "2g",
            help = "stop after moving this much; at most 16g without --over-the-limit"
        )]
        max: u64,
        #[arg(
            long,
            help = "allow a run longer than 10 seconds or larger than 16 GiB on the shared storage network"
        )]
        over_the_limit: bool,
    },
}

#[derive(Clone, Copy, ValueEnum, PartialEq, Eq)]
enum Op {
    Read,
    Write,
}

fn size(s: &str) -> Result<u64, String> {
    let lower = s.trim().to_ascii_lowercase();
    let (digits, unit) = match lower.as_bytes().last() {
        Some(b'k') => (&lower[..lower.len() - 1], 1u64 << 10),
        Some(b'm') => (&lower[..lower.len() - 1], 1 << 20),
        Some(b'g') => (&lower[..lower.len() - 1], 1 << 30),
        Some(b't') => (&lower[..lower.len() - 1], 1 << 40),
        _ => (lower.as_str(), 1),
    };
    let n: u64 = digits.parse().map_err(|e| format!("{s}: {e}"))?;
    n.checked_mul(unit).ok_or_else(|| format!("{s}: too large"))
}

fn uuid(s: &str) -> Result<[u8; 16]> {
    let hex: Vec<u8> = s.bytes().filter(|c| *c != b'-').collect();
    if hex.len() != 32 {
        bail!("{s}: not a UUID");
    }
    let mut out = [0u8; 16];
    for (o, pair) in out.iter_mut().zip(hex.as_chunks::<2>().0) {
        let text = std::str::from_utf8(pair).context("not hexadecimal")?;
        *o = u8::from_str_radix(text, 16).with_context(|| s.to_owned())?;
    }
    Ok(out)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn kib(b: Option<u64>) -> String {
    b.map_or_else(|| "no limit".to_owned(), |b| format!("{} KiB", b >> 10))
}

impl TargetArgs {
    fn target(&self) -> Result<Target> {
        let base = u32::from(self.addr);
        let host_id = self.host_id.as_deref().context("--host-id is required")?;
        Ok(Target {
            paths: (0..u32::from(self.paths))
                .map(|i| SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(base + i), self.port)))
                .collect(),
            subsystem: self.subsystem.clone(),
            host_nqn: self.host_nqn.clone(),
            host_id: uuid(host_id)?,
        })
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout)
    }
}

fn identify(t: &TargetArgs, only: Option<usize>) -> Result<()> {
    let target = t.target()?;
    let paths = only.unwrap_or(target.paths.len()).min(target.paths.len());
    for &path in &target.paths[..paths] {
        let start = Instant::now();
        let id = virtax_pool::identify(&target, path, t.timeout())?;
        let c = &id.controller;
        println!(
            "{path}: controller {} in {:.1} ms: {} {} firmware {}",
            id.cntlid,
            start.elapsed().as_secs_f64() * 1e3,
            c.model,
            c.serial,
            c.firmware
        );
        println!(
            "  queue depth {}, I/O queues given {}, mdts {} (largest transfer {}), write zeroes {} (largest {}), volatile cache {}, {} bytes in capsule, cpda {}, maxh2cdata {}",
            (id.cap & 0xffff) + 1,
            id.queues,
            c.mdts,
            kib(id.largest_transfer),
            c.writes_zeroes(),
            kib(id.largest_zeroes),
            c.volatile_cache,
            c.in_capsule(),
            id.cpda,
            id.max_h2c_data
        );
        for n in &id.namespaces {
            println!(
                "  namespace {}: nguid {}, {} GiB in {}-byte blocks",
                n.nsid,
                hex(&n.nguid),
                n.bytes() >> 30,
                1u64 << n.block_shift
            );
        }
    }
    Ok(())
}

struct Bench {
    op: Op,
    bs: u64,
    depth: usize,
    seconds: f64,
    area: u64,
    area_len: u64,
    max: u64,
}

fn bench(volume: &PoolVolume, b: &Bench) -> Result<()> {
    let slots = b.area_len / b.bs;
    if slots == 0 {
        bail!("the area is smaller than one I/O");
    }
    if b.area
        .checked_add(b.area_len)
        .is_none_or(|end| end > volume.size())
    {
        bail!("the area reaches past the end of the volume");
    }
    let data: Arc<[u8]> = (0..b.bs).map(|i| (i.wrapping_mul(7) + 3) as u8).collect();
    let moved = AtomicU64::new(0);
    let failed = AtomicU64::new(0);
    let latencies = Mutex::new(Vec::<Duration>::new());
    let stop = AtomicBool::new(false);
    let start = Instant::now();
    let deadline = start + Duration::from_secs_f64(b.seconds);
    std::thread::scope(|s| {
        for worker in 0..b.depth {
            let (moved, failed, latencies, stop, data) =
                (&moved, &failed, &latencies, &stop, data.clone());
            s.spawn(move || {
                let mut buf = vec![0u8; b.bs as usize];
                let mut mine = Vec::new();
                let mut seed = 0x9e37_79b9_7f4a_7c15u64 ^ (worker as u64 + 1);
                let mut next = worker as u64;
                while !stop.load(Ordering::Relaxed)
                    && Instant::now() < deadline
                    && moved.load(Ordering::Relaxed) < b.max
                {
                    let slot = match b.bs {
                        0..=4096 => {
                            seed ^= seed << 13;
                            seed ^= seed >> 7;
                            seed ^= seed << 17;
                            seed % slots
                        }
                        _ => {
                            next += b.depth as u64;
                            next % slots
                        }
                    };
                    let at = b.area + slot * b.bs;
                    let began = Instant::now();
                    let r = match b.op {
                        Op::Read => volume.read(at, &mut buf),
                        Op::Write => volume.write(at, &data),
                    };
                    match r {
                        Ok(()) => {
                            mine.push(began.elapsed());
                            moved.fetch_add(b.bs, Ordering::Relaxed);
                        }
                        Err(e) => {
                            eprintln!("{e}");
                            failed.fetch_add(1, Ordering::Relaxed);
                            stop.store(true, Ordering::Relaxed);
                        }
                    }
                }
                if let Ok(mut all) = latencies.lock() {
                    all.extend(mine);
                }
            });
        }
    });
    if b.op == Op::Write {
        volume.flush()?;
    }
    let took = start.elapsed().as_secs_f64();
    let mut lat = latencies.into_inner().unwrap_or_default();
    lat.sort();
    let pct = |p: f64| {
        lat.get(((lat.len() as f64 * p) as usize).min(lat.len().saturating_sub(1)))
            .map_or(0.0, |d| d.as_secs_f64() * 1e6)
    };
    println!(
        "{} {} KiB, {} outstanding: {} ops in {:.2} s = {:.0} ops/s, {:.1} MB/s; latency us p50 {:.0} p99 {:.0} max {:.0}; failed {}",
        match b.op {
            Op::Read => "read",
            Op::Write => "write",
        },
        b.bs >> 10,
        b.depth,
        lat.len(),
        took,
        lat.len() as f64 / took,
        moved.load(Ordering::Relaxed) as f64 / took / 1e6,
        pct(0.5),
        pct(0.99),
        pct(1.0),
        failed.load(Ordering::Relaxed)
    );
    match failed.load(Ordering::Relaxed) {
        0 => Ok(()),
        n => bail!("{n} commands failed"),
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Identify { only } => identify(&cli.target, only),
        Command::Bench {
            nguid,
            op,
            bs,
            connections,
            depth,
            seconds,
            area,
            area_len,
            max,
            over_the_limit,
        } => {
            if !over_the_limit && (seconds > MOST_SECONDS || max > MOST_BYTES) {
                bail!(
                    "a run on the shared storage network is at most {MOST_SECONDS} seconds and {} GiB; give --over-the-limit to go past that",
                    MOST_BYTES >> 30
                );
            }
            let started = Instant::now();
            let volume = PoolVolume::connect(&Config {
                target: cli.target.target()?,
                nguid: uuid(&nguid)?,
                connections,
                timeout: cli.target.timeout(),
            })?;
            eprintln!(
                "connected {connections} controllers in {:.1} ms: {} GiB in {}-byte blocks",
                started.elapsed().as_secs_f64() * 1e3,
                volume.size() >> 30,
                volume.block()
            );
            bench(
                &volume,
                &Bench {
                    op,
                    bs,
                    depth,
                    seconds,
                    area,
                    area_len,
                    max,
                },
            )
        }
    }
}

fn main() -> ExitCode {
    virtax_program::logs();
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
