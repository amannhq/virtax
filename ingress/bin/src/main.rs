use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
struct Flags {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    node: NodeFlags,
}

#[derive(Subcommand)]
enum Command {
    /// Read a configuration as the ingress node's start does, and say "ok" or why it cannot be used, with none of its values
    CheckConfig {
        #[arg(long)]
        config: PathBuf,
    },
}

#[derive(clap::Args)]
struct NodeFlags {
    #[arg(long, required = true)]
    config: Option<PathBuf>,
    #[arg(long)]
    state: Option<PathBuf>,
    #[arg(long)]
    fake_init: Option<PathBuf>,
    #[arg(long)]
    edge: Vec<String>,
    /// Where the packet programs pin their maps and links, an absolute path.
    /// Beside a worker on one host the ingress node needs a directory of its
    /// own, and a network namespace of its own too: the devices
    /// (virtax-net-tun, virtax-net0) and the outside table are named alike.
    #[arg(long, default_value = virtax_network::PIN_DIRECTORY)]
    pins: PathBuf,
}

#[tokio::main]
async fn main() -> ExitCode {
    let flags = Flags::parse();
    if let Some(Command::CheckConfig { config }) = flags.command {
        return virtax_program::checked::config_checked(
            virtax_ingress::configuration::Configuration::load(&config).map(drop),
        );
    }
    let NodeFlags {
        config,
        state,
        fake_init,
        edge,
        pins,
    } = flags.node;
    if !pins.is_absolute() {
        eprintln!(
            "error: --pins {} is no absolute path: a unit runs from /, so name the directory in full",
            pins.display()
        );
        return ExitCode::from(2);
    }
    let Some(config) = config else {
        eprintln!("error: --config names the ingress node's configuration");
        return ExitCode::from(2);
    };
    let loaded = match virtax_ingress::configuration::Configuration::load(&config) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("error: {:#}", anyhow::Error::from(error));
            return ExitCode::FAILURE;
        }
    };
    let telemetry = match virtax_program::telemetry::init(
        virtax_program::telemetry::Service::Ingress,
        Some(loaded.cluster.own.name.as_str()),
        loaded.cluster.common.telemetry.as_ref(),
    ) {
        Ok(telemetry) => telemetry,
        Err(error) => {
            eprintln!("error: {:#}", anyhow::Error::from(error));
            return ExitCode::FAILURE;
        }
    };
    let ran = virtax_ingress::run(virtax_ingress::Flags {
        config,
        state,
        fake_init,
        edge,
        pins,
    })
    .await;
    telemetry.ended(ran)
}
