use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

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

/// The longest the vmm waits, once it stops serving, for its last telemetry to be flushed and closed.
const CLOSING: Duration = Duration::from_secs(5);

/// The longest the runtime's end waits for work still running: a blocking task that never ends (a flush whose
/// answer needed the runtime's own workers) must not keep the process from exiting.
const ENDING: Duration = Duration::from_secs(2);

/// For tests: how long the closing waits before it closes the telemetry (VIRTAX_VMM_TEST_CLOSE_DELAY_MS), so that
/// a test can hold the close open while the vmm ends.
fn close_delay() -> Option<Duration> {
    std::env::var("VIRTAX_VMM_TEST_CLOSE_DELAY_MS")
        .ok()?
        .parse()
        .ok()
        .map(Duration::from_millis)
}

fn main() -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("the vmm's runtime does not start: {error}");
            return ExitCode::FAILURE;
        }
    };
    let code = runtime.block_on(async {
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
    });
    runtime.shutdown_timeout(ENDING);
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
            let delay = close_delay();
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(delay) = delay {
                    std::thread::sleep(delay);
                }
                telemetry.close()
            })
            .await;
        })
    };
    let served = virtax_program::serve_unix(
        Server::builder().add_service(layer.layer(VmmServer::new(orders.clone()))),
        &flags.orders,
        stop.clone(),
    )
    .await;
    // Serving may end without the stop (an error): the stop is given, so that the closing runs. The closing is
    // waited for, never cut off: its flush is answered by the runtime's own tasks, which a runtime that ends while
    // it waits never runs again.
    stop.cancel();
    if tokio::time::timeout(CLOSING, closing).await.is_err() {
        tracing::warn!(after = ?CLOSING, "the vmm's last telemetry was not closed in time; it ends without it");
    }
    orders.finish().await;
    served?;
    Ok(())
}
