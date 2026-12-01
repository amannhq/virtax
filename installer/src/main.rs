mod control_api;
mod render;
mod spec;
mod ssh;
mod state;
#[cfg(test)]
mod tests;
mod up;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "virtax-install",
    about = "Install and configure a Virtax cluster over SSH"
)]
struct Flags {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Install or converge a Virtax cluster described by a cluster.toml file
    Up {
        /// Path to the cluster specification TOML file
        cluster: PathBuf,
        /// Directory for generated cluster secrets and operator API key
        #[arg(long)]
        state: Option<PathBuf>,
        /// Validate cluster.toml and render node configurations without touching remote hosts
        #[arg(long)]
        dry_run: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    virtax_program::logs();
    let _ = rustls::crypto::ring::default_provider().install_default();

    let flags = Flags::parse();
    let result = match flags.command {
        Command::Up {
            cluster,
            state,
            dry_run,
        } => up::run(&cluster, state.as_deref(), dry_run).await,
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}
