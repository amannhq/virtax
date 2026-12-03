use super::handover::{Handed, hand_over_ending, hand_over_named};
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

/// A move whose other worker has a vmm built ahead switches as one change:
/// the disk is let go as it is, not dropped; no point is taken; the cluster
/// has the machine and its volume on the other worker, the volume's live
/// layer the one it had.
#[tokio::test]
async fn a_move_to_a_worker_with_a_vmm_built_ahead_switches_as_one_change_with_no_point() {
    let Handed {
        comings,
        here,
        state,
        ..
    } = hand_over_named("prepared-m", Some(built())).await;
    let here = here.lock().unwrap();
    assert_eq!(
        here.released,
        vec![String::from("prepared-m.root")],
        "the machine's disk is let go as it is, once"
    );
    assert!(
        here.dropped.is_empty(),
        "nothing of the disk is dropped: it is the other worker's now ({:?})",
        here.dropped
    );
    assert_eq!(
        here.freezes, 0,
        "no disk is frozen for the move: its rounds follow the disk instead"
    );
    assert!(
        here.disks
            .contains(&("give up", String::from("prepared-m.root"))),
        "the disk is given up here once the switch is agreed: {:?}",
        here.disks
    );
    assert!(
        !here.disks.iter().any(|(what, _)| *what == "resume"),
        "{:?}",
        here.disks
    );
    let machine = &state.machines[&MachineId::from("prepared-m")];
    assert_eq!(machine.on, Some("worker-1".into()));
    assert_eq!(machine.moving, None);
    assert_eq!(
        machine.from, None,
        "the machine is carried on from no point"
    );
    assert!(
        state
            .points
            .values()
            .all(|point| point.of != MachineId::from("prepared-m")),
        "no point of the machine is taken for its move"
    );
    let volume = &state.volumes[&VolumeName::from("prepared-m.root")];
    assert_eq!(volume.open, Some("worker-1".into()));
    let [handed] = comings.as_slice() else {
        panic!("worker-1 is handed the machine's connections once: {comings:?}");
    };
    assert!(handed.handed_over && handed.memory.is_empty() && handed.point.is_empty());
}

/// A move whose other worker has no vmm built ahead switches as before,
/// through a point.
#[tokio::test]
async fn a_move_to_a_worker_without_a_vmm_built_ahead_switches_through_a_point() {
    let Handed { here, state, .. } = hand_over_named("m", Some(built())).await;
    let here = here.lock().unwrap();
    assert!(here.released.is_empty(), "no disk is let go as it is");
    assert_eq!(here.dropped, vec![String::from("m.root")]);
    assert!(
        state
            .points
            .values()
            .any(|point| point.of == MachineId::from("m")),
        "the machine's point is taken"
    );
}

/// A switch whose disk the storage server does not let go is called off
/// before any change: the machine runs on here, its disk taken back, and
/// nothing of it is the other worker's.
#[tokio::test]
async fn a_switch_whose_disk_is_not_let_go_is_called_off_and_the_machine_runs_on_here() {
    let Handed {
        here,
        state,
        phases,
        ..
    } = hand_over_ending("prepared-unreleased", Some(built()), "worker-0").await;
    let here = here.lock().unwrap();
    assert!(here.dropped.is_empty(), "{:?}", here.dropped);
    assert_eq!(
        here.warmed
            .iter()
            .filter(|volume| *volume == "prepared-unreleased.root")
            .count(),
        2,
        "its disk is warmed for its start and taken back after the call-off: {:?}",
        here.warmed
    );
    assert_eq!(
        phases,
        vec![machine::Phase::Running as i32],
        "the machine runs on here"
    );
    let machine = &state.machines[&MachineId::from("prepared-unreleased")];
    assert_eq!(machine.on, Some("worker-0".into()));
    assert_eq!(
        state.volumes[&VolumeName::from("prepared-unreleased.root")].open,
        Some("worker-0".into())
    );
}

/// A storage server older than the worker does not know a Release: the
/// switch is called off at once, not when the machine has been held still
/// as long as it may be, and the machine runs on here.
#[tokio::test]
async fn a_switch_whose_storage_server_does_not_know_release_is_called_off_at_once() {
    let started = std::time::Instant::now();
    let Handed { state, phases, .. } =
        hand_over_ending("prepared-unknown", Some(built()), "worker-0").await;
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "called off well within the ten seconds a machine may be held still: {:?}",
        started.elapsed()
    );
    assert_eq!(
        state.machines[&MachineId::from("prepared-unknown")].on,
        Some("worker-0".into())
    );
    assert_eq!(phases, vec![machine::Phase::Running as i32]);
}

/// A switch the cluster refuses after the disk was let go takes the disk
/// back as it was let go, and the machine runs on here.
#[tokio::test]
async fn a_refused_switch_takes_its_disk_back_and_the_machine_runs_on_here() {
    let Handed {
        here,
        state,
        phases,
        ..
    } = hand_over_ending("prepared-refused", Some(built()), "worker-0").await;
    let here = here.lock().unwrap();
    assert_eq!(here.released, vec![String::from("prepared-refused.root")]);
    assert!(
        here.disks
            .contains(&("resume", String::from("prepared-refused.root"))),
        "the disk let go is taken back: {:?}",
        here.disks
    );
    assert!(here.dropped.is_empty(), "{:?}", here.dropped);
    assert_eq!(
        state.machines[&MachineId::from("prepared-refused")].on,
        Some("worker-0".into())
    );
    assert_eq!(phases, vec![machine::Phase::Running as i32]);
}

/// A destination that builds its vmm ahead only after the rounds would have
/// ended still gets the switch with no point: the rounds go on, with the
/// machine running, until it says so.
#[tokio::test]
async fn a_vmm_built_ahead_late_is_waited_for_and_the_move_still_switches_with_no_point() {
    let Handed { here, state, .. } = hand_over_named("late-prepared-m", Some(built())).await;
    let here = here.lock().unwrap();
    assert_eq!(
        here.released,
        vec![String::from("late-prepared-m.root")],
        "the disk is let go as it is: the switch with no point"
    );
    assert!(
        state
            .points
            .values()
            .all(|point| point.of != MachineId::from("late-prepared-m")),
        "no point of the machine is taken"
    );
}
