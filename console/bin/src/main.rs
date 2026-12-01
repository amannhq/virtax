use std::net::SocketAddr;
use std::process::ExitCode;

use clap::Parser;

#[derive(Parser)]
struct Flags {
    #[arg(long, default_value = "[::]:7480")]
    listen: SocketAddr,
    #[arg(long)]
    control: virtax_client::ApiName,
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

async fn run(flags: Flags) -> anyhow::Result<()> {
    let services = virtax_client::reach(&flags.control, None).await?;
    let console = virtax_console::console(virtax_console::Api::new(services.route()));
    let stop = virtax_program::stop_on_signals()?;
    let listener = tokio::net::TcpListener::bind(flags.listen).await?;
    tracing::info!(at = %flags.listen, "listening");
    axum::serve(listener, console)
        .with_graceful_shutdown(stop.cancelled_owned())
        .await?;
    Ok(())
}
