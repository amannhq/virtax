//! A machine on its way to another worker that does not run it, asked back by
//! the worker it moved from, in the order the spec gives against sending it
//! again.

use super::handover::{BROUGHT_BACK, RUNS_ASKED, hand_over_ending};
use super::*;

fn built() -> vmm::AsBuilt {
    vmm::AsBuilt {
        memory: 64 * MIB,
        room_cpus: 1,
        room_memory: 64 * MIB,
        queues: 1,
        present: vec![0],
        reporting: true,
        blocks: vec![vmm::BlockQueues {
            name: "root".into(),
            queues: 1,
        }],
        ..Default::default()
    }
}

fn asked_back(name: &str) -> usize {
    BROUGHT_BACK
        .lock()
        .unwrap()
        .iter()
        .filter(|asked| *asked == name)
        .count()
}

/// The worker a machine moved to does not run it and says it does not: the
/// worker it moved from asks the cluster to have it back once a few seconds
/// have passed, takes its disks and packets back and lets it run on here.
#[tokio::test(flavor = "multi_thread")]
async fn a_machine_the_other_worker_does_not_run_is_asked_back_and_runs_on_here() {
    let name = "prepared-never-runs-back";
    let handed = hand_over_ending(name, Some(built()), "worker-0").await;
    assert_eq!(
        asked_back(name),
        1,
        "asked back once, under the second rules"
    );
    assert_eq!(
        handed.phases,
        vec![i32::from(machine::Phase::Running)],
        "it runs on here"
    );
    let volume = format!("{name}.root");
    assert!(
        !handed
            .here
            .lock()
            .unwrap()
            .disks
            .iter()
            .any(|(what, of)| *what == "give up" && *of == volume),
        "its disks are never given up here: they are this worker's again"
    );
}

/// A machine wanted hibernated by the time it is brought back is hibernated
/// from the copy this worker holds, not let run.
#[tokio::test(flavor = "multi_thread")]
async fn a_machine_wanted_hibernated_when_brought_back_is_hibernated_here_from_its_copy() {
    let name = "prepared-never-runs-back-sleeps";
    let handed = hand_over_ending(name, Some(built()), "worker-0").await;
    assert_eq!(asked_back(name), 1);
    let machine = &handed.state.machines[&MachineId::from(name)];
    assert_eq!(machine.wanted, Phase::Hibernated);
    let hibernating =
        crate::waiting::reason(&MachineId::from(name), crate::waiting::Source::Worker)
            .is_some_and(|why| why.contains("saved in the pool"));
    assert!(
        machine.phase == Phase::Hibernated || hibernating,
        "hibernated here from its copy, or being hibernated: {:?}",
        machine.phase
    );
    assert_eq!(
        crate::waiting::reason(&MachineId::from(name), crate::waiting::Source::Moved),
        None,
        "it no longer says it waits for the worker it moved to"
    );
    assert!(
        handed
            .phases
            .iter()
            .all(|phase| *phase != i32::from(machine::Phase::Running)),
        "never let run here: {:?}",
        handed.phases
    );
}

/// The worker it moved to says it does not run the machine, but runs it by
/// the time the cluster decides: the cluster refuses to bring it back, and
/// this worker gives up its copy once the other runs it.
#[tokio::test(flavor = "multi_thread")]
async fn a_machine_the_cluster_does_not_bring_back_because_the_other_runs_it_is_given_up_here() {
    let name = "prepared-never-runs-said-not-but-runs";
    let handed = hand_over_ending(name, Some(built()), "worker-1").await;
    assert!(asked_back(name) >= 1, "asked back, and refused");
    let kept = handed.kept.expect("what worker-0 kept of it");
    assert!(
        kept.ended,
        "its copy here is given up once worker-1 runs it"
    );
}

/// A machine brought back while it is being sent again is sent no more: the
/// sending in flight ends, nothing is sent after it, and the machine runs on
/// here.
#[tokio::test(flavor = "multi_thread")]
async fn a_machine_brought_back_while_it_is_sent_again_is_sent_no_more_and_runs_on_here() {
    let name = "prepared-again-lost-each-time-back-mid";
    let handed = hand_over_ending(name, Some(built()), "worker-0").await;
    let sent = LASTS
        .lock()
        .unwrap()
        .iter()
        .filter(|(machine, part, _)| machine == name && *part == 0)
        .count();
    assert_eq!(
        sent, 2,
        "its first last and the one sent again when it was brought back, no more"
    );
    assert_eq!(
        asked_back(name),
        0,
        "brought back by the cluster, not asked by this worker"
    );
    assert_eq!(handed.phases, vec![i32::from(machine::Phase::Running)]);
}

/// Under the first rules, which know no bringing back, a machine the other
/// worker does not run is not asked back, nor is that worker asked whether
/// it runs it (which it would keep to): it is held still here, as by the
/// build before, until the other worker runs it.
#[tokio::test(flavor = "multi_thread")]
async fn under_the_first_rules_a_machine_is_never_asked_back_and_is_held_until_it_runs_there() {
    let name = "prepared-never-runs-back-rules-one";
    let handed = hand_over_ending(name, Some(built()), "worker-1").await;
    assert_eq!(asked_back(name), 0, "not asked back");
    assert!(
        !RUNS_ASKED.lock().unwrap().iter().any(|asked| asked == name),
        "the other worker is not asked whether it runs it, so it promises nothing"
    );
    let kept = handed.kept.expect("what worker-0 kept of it");
    assert_eq!(
        kept.held,
        vec![i32::from(machine::Phase::Paused)],
        "held still here"
    );
    assert!(kept.ended, "and given up once worker-1 runs it");
}
