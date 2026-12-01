use std::time::Duration;

use virtax_program::testing::{Running, unix};
use virtax_vmm::vmm_client::VmmClient;
use virtax_vmm::*;

#[tokio::test]
async fn the_last_logs_reach_the_open_telemetry_stream_before_it_ends() {
    let directory = tempfile::tempdir().unwrap();
    let orders = directory.path().join("vmm.sock");
    let mut running = Running::start_with(
        env!("CARGO_BIN_EXE_virtax-vmm"),
        &[
            "--orders",
            orders.to_str().unwrap(),
            "--storage",
            directory.path().join("blocks.sock").to_str().unwrap(),
        ],
        &[("VIRTAX_LOG", "info")],
    );
    let mut vmm = VmmClient::new(unix(&mut running, &orders).await);
    let mut batches = vmm
        .telemetry(TelemetryRequest {
            traces: true,
            logs: true,
        })
        .await
        .expect("the vmm opens its telemetry")
        .into_inner();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let stopped = tokio::spawn(running.stop());
    let mut logs = Vec::new();
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(batch) = batches.message().await.expect("the stream ends cleanly") {
            assert_ne!(
                batch.kind(),
                telemetry_batch::Kind::Unspecified,
                "a batch says what it holds"
            );
            if batch.kind() == telemetry_batch::Kind::Logs {
                logs.push(batch.bytes);
            }
        }
    })
    .await;
    assert!(
        ended.is_ok(),
        "the telemetry stream ends once the vmm stops"
    );
    assert!(
        logs.iter()
            .any(|bytes| bytes.windows(b"stopping".len()).any(|at| at == b"stopping")),
        "the log line written on the signal to stop arrives before the stream ends"
    );
    assert!(stopped.await.unwrap().success());
}
