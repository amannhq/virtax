use super::*;
use prost::Message;
use proto::stored_layer_name::Name;

fn change(change: Change) -> proto::Change {
    proto::Change {
        change: Some(change),
    }
}

fn done<M: Message + Default>(outcome: Outcome) -> M {
    match outcome {
        Outcome::Done(answer) => answer.decode().unwrap(),
        Outcome::Refused(refusal) => panic!("refused: {refusal:?}"),
    }
}

fn report(state: &mut proto::State, reported: Reported) -> Outcome {
    apply(
        state,
        change(Change::Reported(proto::Reported {
            reported: Some(reported),
            ..Default::default()
        })),
    )
}

fn transition(state: &mut proto::State, machine: &str, to: Phase) {
    done::<proto::Placed>(report(
        state,
        Reported::Transition(proto::Transition {
            machine: String::from(machine),
            to: to as i32,
            on: String::from("w1"),
        }),
    ));
}

fn cluster() -> proto::State {
    let mut state = proto::State::default();
    done::<proto::Member>(apply(
        &mut state,
        change(Change::Join(proto::JoinNode {
            name: String::from("w1"),
            at: String::from("10.0.0.1"),
            kind: proto::NodeKind::Worker as i32,
        })),
    ));
    done::<model::Network>(apply(
        &mut state,
        change(Change::CreateNetwork(proto::CreateNetwork {
            id: String::from("n1"),
            made: None,
            described: None,
        })),
    ));
    state
}

fn efi_machine(id: &str, disk: &str, address: &str) -> proto::Change {
    change(Change::CreateMachine(proto::CreateMachine {
        id: String::from(id),
        made: None,
        start: Some(model::Start {
            from: Some(model::start::From::Efi(model::FromEfi {
                disk: String::from(disk),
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
                address: String::from(address),
                egress: None,
                names: Vec::new(),
                ..Default::default()
            })),
        }],
        on: String::from("w1"),
    }))
}

fn disk(state: &mut proto::State, id: &str) {
    done::<model::Disk>(apply(
        state,
        change(Change::CreateDisk(proto::CreateDisk {
            id: String::from(id),
            made: None,
            size: 1 << 30,
            described: None,
            live: format!("{id}-live"),
            base: format!("{id}-base"),
        })),
    ));
    done::<model::Disk>(report(
        state,
        Reported::Ready(proto::ReadyDisk {
            disk: String::from(id),
            size: 0,
            says: None,
        }),
    ));
}

fn grant(state: &mut proto::State, at: u64, name: proto::stored_layer_name::Name) {
    done::<proto::Noted>(report(
        state,
        Reported::Granted(proto::reported::Granted {
            granted: Some(proto::Segment {
                on: String::from("pool-a"),
                at,
                r#use: None,
            }),
            to: Some(proto::StoredLayerName { name: Some(name) }),
            by: String::from("w1"),
        }),
    ));
}

fn taken(state: &mut proto::State, point: &str, machine: &str, memory: &str) {
    done::<proto::Noted>(report(
        state,
        Reported::Taken(proto::TakenHere {
            point: String::from(point),
            of: Some(proto::Taken {
                memory: vec![proto::MemoryRegion {
                    at: 0,
                    size: 1 << 20,
                    layers: vec![String::from(memory)],
                }],
                disks: Vec::new(),
            }),
            machine: String::from(machine),
        }),
    ));
}

#[test]
fn a_hibernation_called_off_leaves_no_point_behind_and_the_next_one_goes_through() {
    let mut state = cluster();
    disk(&mut state, "d1");
    done::<proto::Placed>(apply(&mut state, efi_machine("m1", "d1", "10.1.0.2")));
    transition(&mut state, "m1", Phase::Running);
    done::<proto::Wanted>(apply(
        &mut state,
        change(Change::HibernateMachine(proto::HibernateMachine {
            machine: String::from("m1"),
        })),
    ));
    taken(&mut state, "m1.hibernate.1", "m1", "m1.a");
    assert!(
        state
            .taken
            .iter()
            .any(|known| known.point == "m1.hibernate.1")
    );
    transition(&mut state, "m1", Phase::Running);
    assert_eq!(
        state.machines[0].wanted(),
        Phase::Hibernated,
        "the wish stays"
    );
    assert!(
        state
            .taken
            .iter()
            .all(|known| known.point != "m1.hibernate.1"),
        "the called-off hibernation's own point is gone"
    );
    taken(&mut state, "m1.hibernate.2", "m1", "m1.b");
    grant(&mut state, 0, Name::State(String::from("m1.hibernate.2")));
    done::<proto::Noted>(report(
        &mut state,
        Reported::Kept(String::from("m1.hibernate.2")),
    ));
    transition(&mut state, "m1", Phase::Hibernated);
    assert_eq!(state.machines[0].phase(), Phase::Hibernated);
    assert_eq!(
        state
            .taken
            .iter()
            .map(|known| known.point.as_str())
            .collect::<Vec<_>>(),
        ["m1.hibernate.2"]
    );
}
