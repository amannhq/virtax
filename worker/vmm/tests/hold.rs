use std::time::Duration;

use virtax_program::testing::{Running, unix};
use virtax_vmm::vmm_client::VmmClient;
use virtax_vmm::*;

fn wanted(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn counted(tap: &str, what: &str) -> u64 {
    std::fs::read_to_string(format!("/sys/class/net/{tap}/statistics/{what}"))
        .expect("the tap's counters are readable")
        .trim()
        .parse()
        .expect("a counter is a number")
}

fn knock(address: &str) {
    let _ = std::process::Command::new("ping")
        .args(["-c", "5", "-i", "0.2", "-W", "1", address])
        .output();
}

#[tokio::test]
#[ignore = "holds a tap of the host: needs root and the taps VIRTAX_TRY_HELD and VIRTAX_TRY_LOOSE with an address each"]
async fn a_held_tap_keeps_what_is_sent_to_it_and_a_loose_one_drops_it() {
    let held = wanted("VIRTAX_TRY_HELD");
    let loose = wanted("VIRTAX_TRY_LOOSE");
    let directory = tempfile::tempdir().unwrap();
    let orders = directory.path().join("vmm.sock");
    let program = std::env::var("VIRTAX_TRY_VMM")
        .unwrap_or_else(|_| env!("CARGO_BIN_EXE_virtax-vmm").to_owned());
    let mut running = Running::start(
        &program,
        &[
            "--orders",
            orders.to_str().unwrap(),
            "--storage",
            directory.path().join("blocks.sock").to_str().unwrap(),
        ],
    );
    let mut vmm = VmmClient::new(unix(&mut running, &orders).await);
    vmm.hold(HoldRequest {
        taps: vec![held.clone()],
    })
    .await
    .expect("the tap is held");
    let before = [
        (counted(&held, "tx_packets"), counted(&held, "tx_dropped")),
        (counted(&loose, "tx_packets"), counted(&loose, "tx_dropped")),
    ];
    let knocking = tokio::task::spawn_blocking(|| {
        knock(&wanted("VIRTAX_TRY_HELD_PEER"));
        knock(&wanted("VIRTAX_TRY_LOOSE_PEER"));
    });
    knocking.await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let after = [
        (counted(&held, "tx_packets"), counted(&held, "tx_dropped")),
        (counted(&loose, "tx_packets"), counted(&loose, "tx_dropped")),
    ];
    println!(
        "virtax-try: held tap {held}: {} frames dropped; what was sent waits in the held queue, unread",
        after[0].1 - before[0].1
    );
    println!(
        "virtax-try: loose tap {loose}: {} frames dropped",
        after[1].1 - before[1].1
    );
    assert_eq!(after[0].1, before[0].1, "the held tap dropped frames");
    assert!(after[1].1 > before[1].1, "the loose tap dropped nothing");
    assert!(running.stop().await.success());
}
