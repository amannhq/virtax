use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use tonic::transport::Server;
use tower::Layer;
use virtax_program::telemetry::grpc::{GrpcServerLayer, GrpcTrust, orders_trace_mode};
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
    let telemetry = virtax_program::telemetry::init_vmm();
    let ran = run(Flags::parse(), telemetry.clone()).await;
    let code = match ran {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error:#}");
            ExitCode::FAILURE
        }
    };
    telemetry.shutdown();
    code
}

async fn run(
    flags: Flags,
    telemetry: virtax_program::telemetry::VmmTelemetry,
) -> anyhow::Result<()> {
    let storage = Storage::new(&flags.storage, tokio::runtime::Handle::current());
    let stop = virtax_program::stop_on_signals()?;
    let orders =
        Orders::with_telemetry(storage, flags.assets, stop.clone(), Some(telemetry.sink()));
    let layer = GrpcServerLayer::new(
        GrpcTrust::Internal,
        virtax_vmm::proto::METHODS,
        orders_trace_mode,
    )
    .without_metrics();
    let closing = {
        let (orders, stop) = (orders.clone(), stop.clone());
        tokio::spawn(async move {
            stop.cancelled().await;
            orders.finish().await;
            let _ = tokio::task::spawn_blocking(move || telemetry.close()).await;
        })
    };
    let served = virtax_program::serve_unix(
        Server::builder().add_service(layer.layer(VmmServer::new(orders.clone()))),
        &flags.orders,
        stop,
    )
    .await;
    orders.finish().await;
    closing.abort();
    served?;
    Ok(())
}
