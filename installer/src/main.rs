mod control_api;
mod render;
mod spec;
mod ssh;
mod state;
#[cfg(test)]
mod tests;
mod up;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

const EXAMPLE_CLUSTER: &str = include_str!("../cluster.example.toml");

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
    /// Write a starter cluster.toml template in the current directory
    Init {
        /// Destination file path
        #[arg(default_value = "cluster.toml")]
        path: PathBuf,
        /// Overwrite an existing file
        #[arg(long)]
        force: bool,
    },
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

pub fn write_starter_config(path: &Path, force: bool) -> Result<()> {
    if path.exists() && !force {
        bail!(
            "{} already exists (pass --force to overwrite)",
            path.display()
        );
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    std::fs::write(path, EXAMPLE_CLUSTER)
        .with_context(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    virtax_program::logs();
    let _ = rustls::crypto::ring::default_provider().install_default();

    let flags = Flags::parse();
    let result = match flags.command {
        Command::Init { path, force } => write_starter_config(&path, force).map(|()| {
            println!("Wrote starter cluster config to {}", path.display());
            println!(
                "Edit it with your hosts and NVMe-oF storage, then run:\n  virtax-install up {} --dry-run",
                path.display()
            );
        }),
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
