mod budget;
mod cluster;
mod config;
mod control;
mod host;
mod import;
mod link;
mod names;
mod record;
mod vmm;
mod worker;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Context;
use clap::{Parser, Subcommand};
use tokio::net::UnixListener;
use tokio::sync::Mutex;

use control::{Answer, Request};
use names::*;
use record::{Disk, Record};

const MIB: u64 = 1 << 20;

#[derive(Parser)]
struct Flags {
    #[arg(
        long,
        global = true,
        default_value = "/var/tmp/virtax-stand-in/control.sock"
    )]
    at: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Worker {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        over_the_limit: bool,
    },
    Volume {
        volume: VolumeName,
        #[arg(long)]
        size_mib: u64,
        #[arg(long)]
        over: Vec<LayerName>,
    },
    Create {
        machine: MachineId,
        #[arg(long, value_parser = disk)]
        disk: Vec<Disk>,
        #[arg(long, default_value = "root")]
        boot: BlockName,
        #[arg(long, default_value_t = 2)]
        cpus: u32,
        #[arg(long, default_value_t = 512)]
        memory_mib: u64,
        #[arg(long)]
        address: String,
    },
    Capture {
        machine: MachineId,
        point: PointId,
    },
    Ready {
        point: PointId,
    },
    CarryOn {
        point: PointId,
        machine: MachineId,
    },
    Hibernate {
        machine: MachineId,
    },
    Wake {
        machine: MachineId,
    },
    Remove {
        machine: MachineId,
    },
    Run {
        machine: MachineId,
        #[arg(trailing_var_arg = true, required = true)]
        command: Vec<String>,
    },
    Import {
        layer: LayerName,
        file: PathBuf,
    },
    Show,
    Module,
    Memory {
        machine: MachineId,
    },
    Drop,
    Quit,
}

fn disk(text: &str) -> Result<Disk, String> {
    let (name, volume) = text
        .split_once('=')
        .ok_or_else(|| format!("a disk is BLOCK=VOLUME, not {text:?}"))?;
    Ok(Disk {
        name: name.into(),
        volume: volume.into(),
    })
}

impl Command {
    fn request(self) -> Option<Request> {
        Some(match self {
            Self::Worker { .. } => return None,
            Self::Volume {
                volume,
                size_mib,
                over,
            } => Request::Volume {
                volume,
                size: size_mib * MIB,
                over,
            },
            Self::Create {
                machine,
                disk,
                boot,
                cpus,
                memory_mib,
                address,
            } => Request::Create {
                machine,
                cpus,
                memory: memory_mib * MIB,
                disks: disk,
                boot,
                address,
            },
            Self::Capture { machine, point } => Request::Capture { machine, point },
            Self::Ready { point } => Request::Ready { point },
            Self::CarryOn { point, machine } => Request::CarryOn { point, machine },
            Self::Hibernate { machine } => Request::Hibernate { machine },
            Self::Wake { machine } => Request::Wake { machine },
            Self::Remove { machine } => Request::Remove { machine },
            Self::Run { machine, command } => Request::Run {
                machine,
                command: command.join(" "),
            },
            Self::Import { layer, file } => Request::Import { layer, file },
            Self::Show => Request::Show,
            Self::Module => Request::Module,
            Self::Memory { machine } => Request::Memory { machine },
            Self::Drop => Request::Drop,
            Self::Quit => Request::Quit,
        })
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let flags = Flags::parse();
    let failed = match flags.command {
        Command::Worker {
            config,
            over_the_limit,
        } => {
            virtax_program::logs();
            let limit = match over_the_limit {
                true => budget::Limit::Over,
                false => budget::Limit::Kept,
            };
            work(config, limit).await.err()
        }
        command => {
            let request = command.request().expect("only worker is not a request");
            match control::ask(&flags.at, &request).await {
                Ok(Answer::Done(lines)) => {
                    lines.iter().for_each(|line| println!("{line}"));
                    None
                }
                Ok(Answer::Failed(reason)) => Some(anyhow::anyhow!(reason)),
                Err(error) => Some(error),
            }
        }
    };
    match failed {
        None => ExitCode::SUCCESS,
        Some(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn work(config: PathBuf, limit: budget::Limit) -> anyhow::Result<()> {
    let config = config::Config::load(&config).context("the stand-in's configuration")?;
    std::fs::create_dir_all(&config.work)?;
    let record = match config.record.exists() {
        true => Record::load(&config.record).context("the record")?,
        false => Record::new(virtax_storage::engine::SEGMENT, config.stretches.clone()),
    };
    let cluster = Arc::new(cluster::Cluster::new(
        config.node.clone(),
        config.record.clone(),
        record,
    )?);
    let link = link::Link::open(config.link.clone(), cluster.clone());
    let control_at = config.control.clone();
    let _ = std::fs::remove_file(&control_at);
    let listener = UnixListener::bind(&control_at)
        .with_context(|| format!("cannot listen on {}", control_at.display()))?;
    let worker = Arc::new(worker::Worker::new(config, cluster, link, limit)?);
    let busy = Arc::new(Mutex::new(()));
    let stop = virtax_program::stop_on_signals()?;
    tracing::info!(at = %control_at.display(), "the stand-in listens");
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => accepted?.0,
            () = stop.cancelled() => break,
        };
        let (worker, busy, stop) = (worker.clone(), busy.clone(), stop.clone());
        tokio::spawn(async move {
            let (request, writing) = match control::read(stream).await {
                Ok(read) => read,
                Err(error) => {
                    tracing::warn!("an unreadable request: {error:#}");
                    return;
                }
            };
            let quitting = matches!(request, Request::Quit);
            tracing::info!(?request, "asked");
            let answer = {
                let _turn = busy.lock().await;
                match worker.serve(request).await {
                    Ok(lines) => Answer::Done(lines),
                    Err(error) => {
                        tracing::error!("{error:#}");
                        Answer::Failed(format!("{error:#}"))
                    }
                }
            };
            if let Err(error) = control::answer(writing, &answer).await {
                tracing::warn!("cannot answer: {error:#}");
            }
            if quitting {
                stop.cancel();
            }
        });
    }
    worker.end().await;
    let _ = std::fs::remove_file(&control_at);
    Ok(())
}
