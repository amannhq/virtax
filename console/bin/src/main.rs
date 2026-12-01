use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use virtax_client::api::proof::Proof;
use virtax_cluster::Configuration;
use virtax_console::{Api, Proving, SecretKey, Token};

#[derive(Parser)]
struct Flags {
    #[arg(long, default_value = "[::]:7480")]
    listen: SocketAddr,
    #[arg(long)]
    control: virtax_client::ApiName,
    #[arg(long)]
    config: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> ExitCode {
    virtax_program::logs();
    match run(Flags::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

const TRY_KEY: &str = "VIRTAX_CONSOLE_TRY_KEY";

fn kek(config: &Path) -> anyhow::Result<SecretKey> {
    let configuration = Configuration::load(config)
        .map_err(|error| anyhow::anyhow!("{}: {error}", config.display()))?;
    configuration
        .common
        .kek
        .ok_or_else(|| anyhow::anyhow!("{} names no kek", config.display()))
}

fn proving(config: Option<&Path>) -> anyhow::Result<Proving> {
    let Some(key) = std::env::var_os(TRY_KEY) else {
        let config = config.ok_or_else(|| {
            anyhow::anyhow!("--config names the control node's configuration, whose kek seals what browsers carry")
        })?;
        return Ok(Proving::Sessions(kek(config)?));
    };
    let key = key
        .into_string()
        .map_err(|_| anyhow::anyhow!("{TRY_KEY} is not text"))?;
    Proof::new(&key).map_err(|_| anyhow::anyhow!("{TRY_KEY} cannot travel as a proof"))?;
    tracing::warn!(
        variable = TRY_KEY,
        "for trying only: every browser is signed in with the API key in the variable"
    );
    Ok(Proving::Tried(Token::new(key)))
}

async fn run(flags: Flags) -> anyhow::Result<()> {
    let proving = proving(flags.config.as_deref())?;
    let services = virtax_client::reach(&flags.control, None).await?;
    let console = virtax_console::console(Api::new(services.route()), proving);
    let stop = virtax_program::stop_on_signals()?;
    let listener = tokio::net::TcpListener::bind(flags.listen).await?;
    tracing::info!(at = %flags.listen, "listening");
    axum::serve(listener, console)
        .with_graceful_shutdown(stop.cancelled_owned())
        .await?;
    Ok(())
}
