use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

#[derive(Parser)]
struct Flags {
    #[arg(long)]
    config: PathBuf,
    #[arg(long)]
    state: Option<PathBuf>,
    #[arg(long)]
    fake_init: Option<PathBuf>,
    #[arg(long)]
    edge: Vec<String>,
}

#[tokio::main]
async fn main() -> ExitCode {
    let Flags {
        config,
        state,
        fake_init,
        edge,
    } = Flags::parse();
    let loaded = match virtax_ingress::configuration::Configuration::load(&config) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("error: {error:#}");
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
            eprintln!("error: {error:#}");
            return ExitCode::FAILURE;
        }
    };
    let ran = virtax_ingress::run(virtax_ingress::Flags {
        config,
        state,
        fake_init,
        edge,
    })
    .await;
    telemetry.shutdown();
    match ran {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}
