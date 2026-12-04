//! What a worker answers when asked whether it runs a machine (Reach.Runs),
//! and that a machine it said it does not run is never started behind the
//! cluster's back.

use super::overtaken::holders;
use super::*;
use crate::work::runs::{self as runs_here, Answer};

/// A machine whose guest has run here since it came is said to run here; one
/// with no vmm here is said not to.
#[tokio::test]
async fn a_machine_that_ran_here_runs_and_one_with_no_vmm_does_not() {
    let bench = Bench::new().await;
    bench.create("runs-ran", "10.64.0.3").await;
    want(&bench.local, phase_of("runs-ran", Phase::Running)).await;
    assert_eq!(
        runs_here::answer(&bench.runs, &MachineId::from("runs-ran")),
        Answer::Runs
    );
    assert_eq!(
        runs_here::answer(&bench.runs, &MachineId::from("runs-nowhere")),
        Answer::DoesNot
    );
    bench.end().await;
}

/// A worker asked while it starts a machine, before its guest runs, says it
/// does not run it; the cluster then brings the machine back to the worker it
/// came from, and this worker never starts its guest, though its start was
/// under way.
#[tokio::test]
async fn a_machine_said_not_to_run_here_and_brought_back_is_never_started_here() {
    let bench = Bench::new().await;
    bench
        .here
        .lock()
        .unwrap()
        .warming_slowly
        .insert("runs-back.root".into());
    bench.create("runs-back", "10.64.0.3").await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        holders(&bench.processes, "runs-back"),
        0,
        "its start waits for its disk"
    );
    assert_eq!(
        runs_here::answer(&bench.runs, &MachineId::from("runs-back")),
        Answer::DoesNot,
        "its guest has not run here"
    );
    bench
        .local
        .change(|state| {
            let back = state
                .machines
                .get_mut(&MachineId::from("runs-back"))
                .unwrap();
            back.on = Some("worker-1".into());
            back.moving = None;
        })
        .unwrap();
    bench
        .here
        .lock()
        .unwrap()
        .warming_slowly
        .remove("runs-back.root");
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            holders(&bench.processes, "runs-back"),
            0,
            "the guest of a machine brought back is never started here"
        );
    }
    bench.end().await;
}
