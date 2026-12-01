use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use tonic::transport::Server;
use virtax_vmm::orders::Orders;
use virtax_vmm::storage::Storage;
use virtax_vmm::vmm_server::VmmServer;

#[derive(Parser)]
struct Flags {
    #[arg(long)]
    orders: PathBuf,
    #[arg(long, default_value = virtax_storage::BLOCKS)]
    storage: PathBuf,
    #[arg(long, default_value = virtax_vmm::assets::CACHE)]
    assets: PathBuf,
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
    let storage = Storage::new(&flags.storage, tokio::runtime::Handle::current());
    let stop = virtax_program::stop_on_signals()?;
    let orders = Orders::new(storage, flags.assets, stop.clone());
    let served = virtax_program::serve_unix(
        Server::builder().add_service(VmmServer::new(orders.clone())),
        &flags.orders,
        stop,
    )
    .await;
    orders.finish().await;
    served?;
    Ok(())
}
