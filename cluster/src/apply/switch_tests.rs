use super::*;

fn change(change: Change) -> proto::Change {
    proto::Change {
        change: Some(change),
    }
}

fn done(outcome: Outcome) -> Answer {
    match outcome {
        Outcome::Done(answer) => answer,
        Outcome::Refused(refusal) => panic!("refused: {refusal:?}"),
    }
}

fn report(by: &str, sequence: u64, reported: Reported) -> proto::Change {
    change(Change::Reported(proto::Reported {
        reported: Some(reported),
        by: String::from(by),
        incarnation: 1,
        sequence,
    }))
}

fn place(at: u64) -> proto::Segment {
    proto::Segment {
        on: String::from("pool"),
        at,
        r#use: None,
    }
}

const LIVE: &str = "d1-live";

/// A machine running on w1 with its disk d1, two places granted to the
/// disk's live layer by w1 (its reports 1 and 2), moving to w2.
fn moving() -> proto::State {
    let mut state = proto::State::default();
    for (name, at) in [("w1", "10.0.0.1"), ("w2", "10.0.0.2")] {
        done(apply(
            &mut state,
            change(Change::Join(proto::JoinNode {
                name: String::from(name),
                at: String::from(at),
                kind: proto::NodeKind::Worker as i32,
            })),
        ));
        done(apply(
            &mut state,
            change(Change::Health(proto::FoundHealth {
                node: String::from(name),
                found: proto::Found::Alive as i32,
            })),
        ));
    }
    done(apply(
        &mut state,
        change(Change::CreateNetwork(proto::CreateNetwork {
            id: String::from("n1"),
            made: None,
            described: None,
            range: None,
        })),
    ));
    done(apply(
        &mut state,
        change(Change::CreateDisk(proto::CreateDisk {
            id: String::from("d1"),
            made: None,
            size: 1 << 30,
            described: None,
            live: String::from(LIVE),
            base: String::from("d1-base"),
        })),
    ));
    done(apply(
        &mut state,
        change(Change::Reported(proto::Reported {
            reported: Some(Reported::Ready(proto::ReadyDisk {
                disk: String::from("d1"),
                size: 0,
                says: None,
            })),
            ..Default::default()
        })),
    ));
    done(apply(
        &mut state,
        change(Change::CreateMachine(proto::CreateMachine {
            id: String::from("m1"),
            made: None,
            start: Some(model::Start {
                from: Some(model::start::From::Efi(model::FromEfi {
                    disk: String::from("d1"),
                    size: Some(model::Size {
                        cpus: 2,
                        memory: 1 << 30,
                        most: None,
                    }),
                })),
            }),
            described: None,
            devices: vec![proto::NewDevice {
                kind: Some(proto::new_device::Kind::Net(proto::NewNet {
                    name: String::from("eth0"),
                    network: String::from("n1"),
                    address: String::from("10.1.0.2"),
                    ..Default::default()
                })),
            }],
            on: String::from("w1"),
        })),
    ));
    done(apply(
        &mut state,
        change(Change::Reported(proto::Reported {
            reported: Some(Reported::Transition(proto::Transition {
                machine: String::from("m1"),
                to: Phase::Running as i32,
                on: String::from("w1"),
            })),
            ..Default::default()
        })),
    ));
    for (sequence, at) in [(1, 7), (2, 9)] {
        done(apply(
            &mut state,
            report(
                "w1",
                sequence,
                Reported::Granted(proto::reported::Granted {
                    granted: Some(place(at)),
                    to: Some(disk_layer(LIVE)),
                    by: String::from("w1"),
                    also: Vec::new(),
                }),
            ),
        ));
    }
    done(apply(
        &mut state,
        change(Change::MoveMachine(proto::MoveMachine {
            machine: String::from("m1"),
            to: String::from("w2"),
            held_still_at_most: None,
        })),
    ));
    state
}

fn switch(held: &[u64]) -> proto::Switch {
    proto::Switch {
        machine: String::from("m1"),
        from: String::from("w1"),
        to: String::from("w2"),
        volumes: vec![proto::switch::Volume {
            volume: String::from("d1"),
            live: String::from(LIVE),
            end: 4096,
            sequence: 12,
            held: held.iter().map(|at| place(*at)).collect(),
        }],
        incarnation: 1,
        sequence: 2,
    }
}

fn holders(state: &proto::State) -> Vec<(u64, String)> {
    state
        .segments
        .iter()
        .filter_map(|segment| match &segment.r#use {
            Some(proto::segment::Use::Held(held)) => Some((segment.at, held.by.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_switch_as_expected_places_the_machine_on_the_worker_it_moves_to_with_its_volumes_and_their_places()
 {
    let mut state = moving();
    assert_eq!(state.machines[0].on.as_deref(), Some("w1"));
    let answer = done(apply(&mut state, change(Change::Switch(switch(&[7, 9])))));
    let placed: proto::Placed = answer.decode().unwrap();
    assert_eq!(placed.on.as_deref(), Some("w2"));
    assert_eq!(placed.moving, None);
    let machine = &state.machines[0];
    assert_eq!(
        (
            machine.on.as_deref(),
            machine.moving.as_deref(),
            machine.phase()
        ),
        (Some("w2"), None, Phase::Running)
    );
    let volume = &state.volumes[0];
    assert_eq!(
        (volume.open.as_deref(), volume.held.as_deref()),
        (Some("w2"), Some("w2"))
    );
    assert_eq!(
        volume.left,
        Some(proto::LiveLeft {
            layer: String::from(LIVE),
            end: 4096,
            sequence: 12,
        })
    );
    assert_eq!(
        holders(&state),
        [(7, String::from("w2")), (9, String::from("w2"))]
    );
    assert!(state.regions.iter().all(|region| region.machine != "m1"));
}

#[test]
fn a_switch_the_state_is_not_as_expected_for_is_refused_and_changes_nothing() {
    let base = moving();
    let mut cases: Vec<(&str, proto::State, proto::Switch)> = vec![
        ("a place it does not name", base.clone(), switch(&[7])),
        ("a place not held", base.clone(), switch(&[7, 9, 11])),
        (
            "a report not applied yet",
            base.clone(),
            proto::Switch {
                sequence: 3,
                ..switch(&[7, 9])
            },
        ),
        (
            "another worker it leaves",
            base.clone(),
            proto::Switch {
                from: String::from("w2"),
                to: String::from("w1"),
                ..switch(&[7, 9])
            },
        ),
        (
            "a volume twice",
            base.clone(),
            proto::Switch {
                volumes: [switch(&[7, 9]).volumes, switch(&[7, 9]).volumes].concat(),
                ..switch(&[7, 9])
            },
        ),
        (
            "no volume",
            base.clone(),
            proto::Switch {
                volumes: Vec::new(),
                ..switch(&[7, 9])
            },
        ),
    ];
    let mut frozen = base.clone();
    done(apply(
        &mut frozen,
        report(
            "w1",
            3,
            Reported::Frozen(proto::reported::Frozen {
                frozen: String::from("d1"),
                live: String::from("d1-next"),
            }),
        ),
    ));
    cases.push(("a live layer frozen since", frozen, switch(&[7, 9])));
    let mut excluded = base.clone();
    done(apply(
        &mut excluded,
        change(Change::Exclude(proto::ExcludeNode {
            node: String::from("w2"),
        })),
    ));
    cases.push(("a worker that takes no machines", excluded, switch(&[7, 9])));
    let mut not_moving = base.clone();
    not_moving.machines[0].moving = None;
    cases.push(("a machine not moving", not_moving, switch(&[7, 9])));
    for (case, start, told) in cases {
        let mut state = start.clone();
        let outcome = apply(&mut state, change(Change::Switch(told)));
        assert!(
            matches!(&outcome, Outcome::Refused(refusal) if refusal.detail_type == "virtax.cluster.NotSwitched"),
            "{case}: {outcome:?}"
        );
        assert!(state == start, "{case}: a refused switch changes nothing");
    }
}

#[test]
fn a_switch_that_arrives_after_its_move_was_called_off_is_refused_and_changes_nothing() {
    let mut state = moving();
    done(apply(
        &mut state,
        report(
            "w1",
            3,
            Reported::Stayed(proto::reported::Stayed {
                machine: String::from("m1"),
                why: String::from("the switch was refused: it runs on here"),
                doing: proto::Doing::Move as i32,
                ..Default::default()
            }),
        ),
    ));
    assert_eq!(state.machines[0].moving, None);
    let before = state.clone();
    let mut late = switch(&[7, 9]);
    late.incarnation = 0;
    late.sequence = 0;
    for proposed in [switch(&[7, 9]), late] {
        let outcome = apply(&mut state, change(Change::Switch(proposed)));
        let Outcome::Refused(refusal) = outcome else {
            panic!("a switch after its move was called off is agreed: {outcome:?}");
        };
        let not = proto::NotSwitched::decode(refusal.detail.as_slice()).unwrap();
        assert_eq!(not.why, "the machine is not moving to that worker");
        assert!(state == before, "a refused switch changed the state");
    }
    assert_eq!(state.machines[0].on.as_deref(), Some("w1"));
}

#[test]
fn after_the_switch_the_worker_it_left_reports_of_the_machine_no_more() {
    let mut state = moving();
    done(apply(&mut state, change(Change::Switch(switch(&[7, 9])))));
    let outcome = apply(
        &mut state,
        report(
            "w1",
            3,
            Reported::Waiting(proto::reported::Waiting {
                machine: String::from("m1"),
                why: Some(String::from("late")),
            }),
        ),
    );
    assert!(
        matches!(&outcome, Outcome::Refused(refusal) if refusal.detail_type == "virtax.cluster.NotItsWorker"),
        "{outcome:?}"
    );
}

#[test]
fn a_moving_machine_is_neither_plugged_nor_unplugged_until_its_move_is_over() {
    let plug = || {
        change(Change::PlugDevice(proto::PlugDevice {
            machine: String::from("m1"),
            device: Some(proto::NewDevice {
                kind: Some(proto::new_device::Kind::Net(proto::NewNet {
                    name: String::from("eth1"),
                    network: String::from("n1"),
                    address: String::from("10.1.0.3"),
                    ..Default::default()
                })),
            }),
        }))
    };
    let unplug = || {
        change(Change::UnplugDevice(proto::UnplugDevice {
            machine: String::from("m1"),
            name: String::from("eth0"),
        }))
    };
    let mut state = moving();
    for (what, asked) in [("plug", plug()), ("unplug", unplug())] {
        let before = state.clone();
        let outcome = apply(&mut state, asked);
        assert!(
            matches!(&outcome, Outcome::Refused(refusal) if refusal.detail_type == "virtax.machine.WrongPhase"),
            "{what} while moving: {outcome:?}"
        );
        assert_eq!(state, before, "{what} while moving changed the state");
    }
    state.machines[0].moving = None;
    done(apply(&mut state, plug()));
    done(apply(&mut state, unplug()));
}

#[test]
fn a_block_plugged_into_a_running_machine_is_open_on_its_worker_and_moves_with_it() {
    fn plugged_of(state: &proto::State, name: &str) -> Option<(Option<String>, Option<String>)> {
        state
            .volumes
            .iter()
            .find(|volume| volume.name == name)
            .map(|volume| (volume.open.clone(), volume.held.clone()))
    }
    let mut state = moving();
    state.machines[0].moving = None;
    done(apply(
        &mut state,
        change(Change::CreateDisk(proto::CreateDisk {
            id: String::from("d2"),
            made: None,
            size: 1 << 26,
            described: None,
            live: String::from("d2-live"),
            base: String::from("d2-base"),
        })),
    ));
    done(apply(
        &mut state,
        change(Change::Reported(proto::Reported {
            reported: Some(Reported::Ready(proto::ReadyDisk {
                disk: String::from("d2"),
                size: 0,
                says: None,
            })),
            ..Default::default()
        })),
    ));
    assert_eq!(plugged_of(&state, "d2"), Some((None, None)));
    done(apply(
        &mut state,
        change(Change::PlugDevice(proto::PlugDevice {
            machine: String::from("m1"),
            device: Some(proto::NewDevice {
                kind: Some(proto::new_device::Kind::Block(model::BlockDevice {
                    name: String::from("extra"),
                    disk: String::from("d2"),
                    ..Default::default()
                })),
            }),
        })),
    ));
    let on = Some(String::from("w1"));
    assert_eq!(
        plugged_of(&state, "d2"),
        Some((on.clone(), on)),
        "open and held on the worker the machine runs on, as its transition would have set them"
    );
    done(apply(
        &mut state,
        change(Change::MoveMachine(proto::MoveMachine {
            machine: String::from("m1"),
            to: String::from("w2"),
            held_still_at_most: None,
        })),
    ));
    let mut both = switch(&[7, 9]);
    both.volumes.push(proto::switch::Volume {
        volume: String::from("d2"),
        live: String::from("d2-live"),
        end: 4096,
        sequence: 1,
        held: Vec::new(),
    });
    done(apply(&mut state, change(Change::Switch(both))));
    let on = Some(String::from("w2"));
    assert_eq!(
        plugged_of(&state, "d2"),
        Some((on.clone(), on)),
        "it moved with the machine"
    );
    done(apply(
        &mut state,
        change(Change::UnplugDevice(proto::UnplugDevice {
            machine: String::from("m1"),
            name: String::from("extra"),
        })),
    ));
    assert_eq!(
        plugged_of(&state, "d2").map(|(open, _)| open),
        Some(None),
        "unplugged, it is open nowhere"
    );
}

#[test]
fn a_block_plugged_into_a_stopped_machine_opens_its_volume_nowhere() {
    let mut state = moving();
    state.machines[0].moving = None;
    done(apply(
        &mut state,
        change(Change::Reported(proto::Reported {
            reported: Some(Reported::Transition(proto::Transition {
                machine: String::from("m1"),
                to: Phase::Stopped as i32,
                on: String::new(),
            })),
            ..Default::default()
        })),
    ));
    done(apply(
        &mut state,
        change(Change::CreateDisk(proto::CreateDisk {
            id: String::from("d2"),
            made: None,
            size: 1 << 26,
            described: None,
            live: String::from("d2-live"),
            base: String::from("d2-base"),
        })),
    ));
    done(apply(
        &mut state,
        change(Change::Reported(proto::Reported {
            reported: Some(Reported::Ready(proto::ReadyDisk {
                disk: String::from("d2"),
                size: 0,
                says: None,
            })),
            ..Default::default()
        })),
    ));
    done(apply(
        &mut state,
        change(Change::PlugDevice(proto::PlugDevice {
            machine: String::from("m1"),
            device: Some(proto::NewDevice {
                kind: Some(proto::new_device::Kind::Block(model::BlockDevice {
                    name: String::from("extra"),
                    disk: String::from("d2"),
                    ..Default::default()
                })),
            }),
        })),
    ));
    let volume = state
        .volumes
        .iter()
        .find(|volume| volume.name == "d2")
        .expect("d2");
    assert_eq!(
        (volume.open.as_deref(), volume.held.as_deref()),
        (None, None),
        "a stopped machine's volumes are open nowhere"
    );
}

#[test]
fn a_block_another_worker_still_has_open_is_not_plugged_until_it_lets_it_go() {
    let mut state = moving();
    state.machines[0].moving = None;
    done(apply(
        &mut state,
        change(Change::CreateDisk(proto::CreateDisk {
            id: String::from("d2"),
            made: None,
            size: 1 << 26,
            described: None,
            live: String::from("d2-live"),
            base: String::from("d2-base"),
        })),
    ));
    done(apply(
        &mut state,
        change(Change::Reported(proto::Reported {
            reported: Some(Reported::Ready(proto::ReadyDisk {
                disk: String::from("d2"),
                size: 0,
                says: None,
            })),
            ..Default::default()
        })),
    ));
    let d2 = state
        .volumes
        .iter()
        .position(|volume| volume.name == "d2")
        .expect("d2");
    state.volumes[d2].held = Some(String::from("w2"));
    let plug = || {
        change(Change::PlugDevice(proto::PlugDevice {
            machine: String::from("m1"),
            device: Some(proto::NewDevice {
                kind: Some(proto::new_device::Kind::Block(model::BlockDevice {
                    name: String::from("extra"),
                    disk: String::from("d2"),
                    ..Default::default()
                })),
            }),
        }))
    };
    let before = state.clone();
    let outcome = apply(&mut state, plug());
    assert!(
        matches!(&outcome, Outcome::Refused(refusal) if refusal.detail_type == "virtax.machine.DiskNotLetGo"),
        "{outcome:?}"
    );
    assert_eq!(state, before, "a refused plug changes nothing");
    state.volumes[d2].held = None;
    done(apply(&mut state, plug()));
    assert_eq!(state.volumes[d2].held.as_deref(), Some("w1"));
}

/// The machine m1 running on w1, with the disk d2 plugged into it as block
/// "extra": open and held on w1, nothing of its live layer in the pool yet.
fn plugged() -> proto::State {
    let mut state = moving();
    state.machines[0].moving = None;
    done(apply(
        &mut state,
        change(Change::CreateDisk(proto::CreateDisk {
            id: String::from("d2"),
            made: None,
            size: 1 << 26,
            described: None,
            live: String::from("d2-live"),
            base: String::from("d2-base"),
        })),
    ));
    done(apply(
        &mut state,
        change(Change::Reported(proto::Reported {
            reported: Some(Reported::Ready(proto::ReadyDisk {
                disk: String::from("d2"),
                size: 0,
                says: None,
            })),
            ..Default::default()
        })),
    ));
    done(apply(&mut state, plug_d2()));
    state
}

fn plug_d2() -> proto::Change {
    change(Change::PlugDevice(proto::PlugDevice {
        machine: String::from("m1"),
        device: Some(proto::NewDevice {
            kind: Some(proto::new_device::Kind::Block(model::BlockDevice {
                name: String::from("extra"),
                disk: String::from("d2"),
                ..Default::default()
            })),
        }),
    }))
}

fn volume_of<'a>(state: &'a proto::State, name: &str) -> &'a proto::Volume {
    state
        .volumes
        .iter()
        .find(|volume| volume.name == name)
        .expect("the volume")
}

fn dropped(state: &mut proto::State, by: &str, sequence: u64, volume: &str) {
    done(apply(
        state,
        report(
            by,
            sequence,
            Reported::Dropped(proto::reported::Dropped {
                node: String::from(by),
                volumes: vec![String::from(volume)],
            }),
        ),
    ));
}

#[test]
fn an_unplugged_disk_stays_held_by_its_worker_until_it_lets_it_go_and_no_other_worker_has_it_before()
 {
    let mut state = plugged();
    done(apply(
        &mut state,
        change(Change::UnplugDevice(proto::UnplugDevice {
            machine: String::from("m1"),
            name: String::from("extra"),
        })),
    ));
    let d2 = volume_of(&state, "d2");
    assert_eq!(
        (d2.open.as_deref(), d2.held.as_deref()),
        (None, Some("w1")),
        "open goes, held stays until w1 lets it go"
    );
    done(apply(
        &mut state,
        change(Change::MoveMachine(proto::MoveMachine {
            machine: String::from("m1"),
            to: String::from("w2"),
            held_still_at_most: None,
        })),
    ));
    done(apply(&mut state, change(Change::Switch(switch(&[7, 9])))));
    assert_eq!(state.machines[0].on.as_deref(), Some("w2"));
    let before = state.clone();
    let outcome = apply(&mut state, plug_d2());
    assert!(
        matches!(&outcome, Outcome::Refused(refusal) if refusal.detail_type == "virtax.machine.DiskNotLetGo"),
        "not plugged on w2 while w1 still has it: {outcome:?}"
    );
    assert_eq!(state, before);
    dropped(&mut state, "w1", 3, "d2");
    done(apply(&mut state, plug_d2()));
    let d2 = volume_of(&state, "d2");
    assert_eq!(
        (d2.open.as_deref(), d2.held.as_deref()),
        (Some("w2"), Some("w2"))
    );
}

/// A disk its worker still holds after its machine stopped may still have
/// writes not in the pool: a copy freezes its live layer as it is, under the
/// name that worker writes it by, and never renames it; the copy is ready
/// only once that layer is whole.
#[test]
fn a_disk_still_held_after_its_machine_stopped_is_frozen_for_a_copy_never_renamed() {
    let mut state = plugged();
    done(apply(
        &mut state,
        report(
            "w1",
            3,
            Reported::Transition(proto::Transition {
                machine: String::from("m1"),
                to: Phase::Stopped as i32,
                on: String::new(),
            }),
        ),
    ));
    let d2 = volume_of(&state, "d2");
    assert_eq!((d2.open.as_deref(), d2.held.as_deref()), (None, Some("w1")));
    let copied = done(apply(
        &mut state,
        change(Change::CopyDisk(proto::CopyDisk {
            id: String::from("c1"),
            made: None,
            disk: String::from("d2"),
            described: None,
            live: String::from("c1-live"),
            source_live: String::from("d2-next"),
        })),
    ));
    let copy: model::Disk = copied.decode().unwrap();
    assert!(
        !copy.ready,
        "not ready while w1 may still write the layer it copies"
    );
    let chain: Vec<(String, Is)> = volume_of(&state, "d2")
        .chain
        .iter()
        .map(|layer| (layer.layer.clone(), layer.is()))
        .collect();
    assert!(
        chain.contains(&(String::from("d2-live"), Is::Frozen)),
        "the layer w1 writes is frozen as it is: {chain:?}"
    );
    assert_eq!(
        chain.last(),
        Some(&(String::from("d2-next"), Is::Live)),
        "{chain:?}"
    );
}
