use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use virtax_cluster::Usage;

use crate::cluster::Cluster;

pub const EVERY: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ticks {
    busy: u64,
    all: u64,
}

fn ticks(stat: &str) -> Option<Ticks> {
    let counts: Vec<u64> = stat
        .lines()
        .find_map(|line| line.strip_prefix("cpu "))?
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let all: u64 = counts.iter().sum();
    let idle = counts.get(3).copied().unwrap_or(0) + counts.get(4).copied().unwrap_or(0);
    Some(Ticks {
        busy: all - idle,
        all,
    })
}

fn load(loadavg: &str, cpus: usize) -> Option<f64> {
    let one: f64 = loadavg.split_whitespace().next()?.parse().ok()?;
    Some(one / cpus.max(1) as f64)
}

fn memory(meminfo: &str) -> Option<f64> {
    let field = |name: &str| -> Option<f64> {
        meminfo
            .lines()
            .find_map(|line| line.strip_prefix(name))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    let total = field("MemTotal:")?;
    let available = field("MemAvailable:")?;
    Some(1.0 - available / total)
}

/// The kibibytes /proc/meminfo gives for `name`, in bytes.
fn bytes(meminfo: &str, name: &str) -> Option<u64> {
    let kib: u64 = meminfo
        .lines()
        .find_map(|line| line.strip_prefix(name))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    kib.checked_mul(1024)
}

/// How much of the host's memory is in use now: all of it but what the kernel
/// could hand out without swapping. The host module's pages for machines count
/// in it; the page cache does not.
fn memory_in_use(meminfo: &str) -> Option<u64> {
    let total = bytes(meminfo, "MemTotal:")?;
    let available = bytes(meminfo, "MemAvailable:")?;
    Some(total.saturating_sub(available))
}

/// How much of the memory not in use the kernel would first have to reclaim,
/// the page cache above all: what it could hand out but has not free now. In
/// use, reclaimable and free together are all of the host's memory.
fn memory_reclaimable(meminfo: &str) -> Option<u64> {
    let available = bytes(meminfo, "MemAvailable:")?;
    let free = bytes(meminfo, "MemFree:")?;
    Some(available.saturating_sub(free))
}

fn memory_total(meminfo: &str) -> Option<u64> {
    let kib: u64 = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kib * 1024)
}

fn busy(before: Ticks, after: Ticks) -> f64 {
    let all = after.all.saturating_sub(before.all);
    match all {
        0 => 0.0,
        all => after.busy.saturating_sub(before.busy) as f64 / all as f64,
    }
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn record_usage_metrics(usage: &Usage) {
    use virtax_program::telemetry::metrics::worker;
    let meter = opentelemetry::global::meter("virtax-worker");
    meter
        .f64_gauge(worker::CPU_BUSY)
        .with_unit("1")
        .build()
        .record(usage.cpu, &[]);
    meter
        .f64_gauge(worker::LOAD)
        .with_unit("1")
        .build()
        .record(usage.load, &[]);
    meter
        .u64_gauge(worker::MEMORY_TOTAL)
        .with_unit("By")
        .build()
        .record(usage.memory_total, &[]);
    if let Some(in_use) = usage.memory_in_use {
        meter
            .u64_gauge(worker::MEMORY_IN_USE)
            .with_unit("By")
            .build()
            .record(in_use, &[]);
    }
    if let Some(reclaimable) = usage.memory_reclaimable {
        meter
            .u64_gauge(worker::MEMORY_RECLAIMABLE)
            .with_unit("By")
            .build()
            .record(reclaimable, &[]);
    }
    if let Some(put_away) = usage.memory_put_away {
        meter
            .u64_gauge(worker::MEMORY_PUT_AWAY)
            .with_unit("By")
            .build()
            .record(put_away, &[]);
    }
    if let Some(room) = usage.put_away_room {
        meter
            .u64_gauge(worker::MEMORY_PUT_AWAY_ROOM)
            .with_unit("By")
            .build()
            .record(room, &[]);
    }
}

pub fn host_memory() -> u64 {
    memory_total(&read("/proc/meminfo")).unwrap_or(0)
}

pub async fn measure<C: Cluster>(cluster: Arc<C>, stop: CancellationToken, putting_away: bool) {
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    let mut before = ticks(&read("/proc/stat"));
    let mut every = tokio::time::interval(EVERY);
    every.tick().await;
    loop {
        tokio::select! {
            _ = every.tick() => {}
            () = stop.cancelled() => return,
        }
        let after = ticks(&read("/proc/stat"));
        let away = putting_away.then(crate::away::held).flatten();
        let usage = Usage {
            load: load(&read("/proc/loadavg"), cpus).unwrap_or(0.0),
            cpu: match (before, after) {
                (Some(before), Some(after)) => busy(before, after),
                _ => 0.0,
            },
            memory: memory(&read("/proc/meminfo")).unwrap_or(0.0),
            cpus: u32::try_from(cpus).unwrap_or(u32::MAX),
            memory_total: memory_total(&read("/proc/meminfo")).unwrap_or(0),
            memory_in_use: memory_in_use(&read("/proc/meminfo")),
            memory_reclaimable: memory_reclaimable(&read("/proc/meminfo")),
            memory_put_away: away.map(|(put_away, _)| put_away),
            put_away_room: away.map(|(_, room)| room),
        };
        before = after;
        record_usage_metrics(&usage);
        cluster.usage(usage).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_in_use_is_all_but_what_the_kernel_could_hand_out() {
        let meminfo = "MemTotal:       1000 kB\nMemFree:          10 kB\nMemAvailable:    250 kB\nCached:         600 kB\n";
        assert_eq!(memory_in_use(meminfo), Some(750 * 1024));
        assert_eq!(memory_in_use("MemTotal: 1000 kB\n"), None);
    }

    #[test]
    fn reclaimable_memory_is_what_could_be_handed_out_but_is_not_free_and_the_three_make_the_whole()
    {
        let meminfo = "MemTotal:       1000 kB\nMemFree:          40 kB\nMemAvailable:    250 kB\nCached:         600 kB\n";
        assert_eq!(memory_reclaimable(meminfo), Some(210 * 1024));
        assert_eq!(
            memory_in_use(meminfo).unwrap() + memory_reclaimable(meminfo).unwrap() + 40 * 1024,
            memory_total(meminfo).unwrap()
        );
        assert_eq!(memory_reclaimable("MemAvailable: 250 kB\n"), None);
    }

    #[test]
    fn usage_is_read_from_what_the_kernel_counts() {
        let before = ticks("cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 1 2 3\n").unwrap();
        let after = ticks("cpu  200 0 200 1300 100 0 0 0 0 0\n").unwrap();
        assert_eq!(
            before,
            Ticks {
                busy: 200,
                all: 1000
            }
        );
        assert!((busy(before, after) - 0.25).abs() < 1e-9);
        assert!((load("3.00 2.00 1.00 1/100 42", 4).unwrap() - 0.75).abs() < 1e-9);
        let used = memory("MemTotal: 1000 kB\nMemFree: 10 kB\nMemAvailable: 250 kB\n").unwrap();
        assert!((used - 0.75).abs() < 1e-9);
    }
}
