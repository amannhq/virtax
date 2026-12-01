use super::*;

fn hibernation_of(local: &Local, machine: &str) -> PointId {
    local
        .state()
        .points
        .iter()
        .find(|(_, point)| {
            point.of == MachineId::from(machine) && point.kept == Kept::ForTheMachineAlone
        })
        .map(|(point, _)| point.clone())
        .expect("the machine has a point of its own")
}

fn vmm_phase(processes: &FakeProcesses, machine: &str) -> Option<i32> {
    processes
        .running
        .lock()
        .unwrap()
        .values()
        .find_map(|(_, vmm)| match &vmm.0.lock().unwrap().holding {
            Some((held, phase)) if held.id == machine => Some(*phase),
            _ => None,
        })
}

fn run_on(processes: &FakeProcesses, machine: &str) {
    for (_, vmm) in processes.running.lock().unwrap().values() {
        if let Some((held, phase)) = &mut vmm.0.lock().unwrap().holding
            && held.id == machine
        {
            *phase = machine::Phase::Running.into();
        }
    }
}

async fn reason_once(id: &MachineId, has: impl Fn(&str) -> bool) -> String {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(why) = crate::waiting::reason(id, crate::waiting::Source::Worker)
                && has(&why)
            {
                return why;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the machine says why it is not hibernated")
}

/// The cluster's state carries no point's state bytes, as control's does not:
/// what a worker that carries a hibernation on finds is a point taken without
/// them, after a restart or any second try.
fn without_bytes(local: &Local, point: &PointId) {
    local
        .change(|state| {
            if let Some(taken) = state
                .points
                .get_mut(point)
                .and_then(|found| found.taken.as_mut())
            {
                taken.state = Saved(Vec::new());
            }
        })
        .unwrap();
}

#[tokio::test]
async fn a_hibernation_carried_on_keeps_the_state_taken_again_from_the_vmm_never_an_empty_one() {
    let bench = Bench::new().await;
    bench.create("m-again", "10.64.0.3").await;
    want(&bench.local, phase_of("m-again", Phase::Running)).await;
    bench.here.lock().unwrap().keeping_fails = true;
    want(
        &bench.local,
        Want::Want {
            machine: "m-again".into(),
            phase: Phase::Hibernated,
        },
    )
    .await;
    let id = MachineId::from("m-again");
    reason_once(&id, |_| true).await;
    let point = hibernation_of(&bench.local, "m-again");
    without_bytes(&bench.local, &point);
    bench.here.lock().unwrap().keeping_fails = false;
    want(&bench.local, phase_of("m-again", Phase::Hibernated)).await;
    assert_eq!(
        bench.kept.lock().unwrap().get(&point.0),
        Some(&vec![7, 7, 7]),
        "the state kept is the one the vmm gave again"
    );
    bench.end().await;
}

#[tokio::test]
async fn a_hibernation_whose_state_cannot_be_taken_again_is_called_off_and_the_machine_runs() {
    let bench = Bench::new().await;
    bench.create("m-off", "10.64.0.3").await;
    want(&bench.local, phase_of("m-off", Phase::Running)).await;
    bench.here.lock().unwrap().keeping_fails = true;
    want(
        &bench.local,
        Want::Want {
            machine: "m-off".into(),
            phase: Phase::Hibernated,
        },
    )
    .await;
    let id = MachineId::from("m-off");
    reason_once(&id, |_| true).await;
    let point = hibernation_of(&bench.local, "m-off");
    without_bytes(&bench.local, &point);
    run_on(&bench.processes, "m-off");
    let why = reason_once(&id, |why| why.contains("called off")).await;
    assert_eq!(
        why,
        "its hibernation was called off: its state could not be saved: it has run on since its state was taken"
    );
    bench.here.lock().unwrap().keeping_fails = false;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(bench.phase("m-off"), Phase::Running);
    assert_eq!(
        vmm_phase(&bench.processes, "m-off"),
        Some(machine::Phase::Running.into()),
        "the machine runs and is not paused again for the wish that stands"
    );
    assert_eq!(bench.regions(), 1, "its memory is still held");
    assert!(
        !bench.kept.lock().unwrap().contains_key(&point.0),
        "no state was kept for the hibernation"
    );
    want(
        &bench.local,
        Want::Want {
            machine: "m-off".into(),
            phase: Phase::Running,
        },
    )
    .await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while crate::waiting::holds(&id, crate::waiting::Source::Worker) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the reason is gone once the machine is as wanted");
    bench.end().await;
}

#[tokio::test]
async fn a_machine_is_not_given_up_before_its_kept_state_reads_back_as_the_bytes_saved() {
    let bench = Bench::new().await;
    bench.create("m-back", "10.64.0.3").await;
    want(&bench.local, phase_of("m-back", Phase::Running)).await;
    bench.here.lock().unwrap().keeping_nothing = true;
    want(
        &bench.local,
        Want::Want {
            machine: "m-back".into(),
            phase: Phase::Hibernated,
        },
    )
    .await;
    let id = MachineId::from("m-back");
    let why = reason_once(&id, |why| why.contains("called off")).await;
    let point = hibernation_of(&bench.local, "m-back");
    assert_eq!(
        why,
        format!(
            "its hibernation was called off: its state could not be saved: what the pool keeps for its point {point} is 0 bytes, not the 3 bytes saved"
        )
    );
    assert_eq!(bench.phase("m-back"), Phase::Running);
    assert_eq!(
        vmm_phase(&bench.processes, "m-back"),
        Some(machine::Phase::Running.into()),
        "the machine is resumed"
    );
    assert_eq!(bench.regions(), 1, "its memory is not given up");
    bench.end().await;
}
