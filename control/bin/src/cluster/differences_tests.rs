use super::*;
use event::What;
use virtax_cluster::proto::{
    Certificate, Gateway, Host, KeptCertificate, KeptGateway, KeptStore, Placed, PublicPort, Zone,
};
use virtax_cluster::state::{Disks, State};
use virtax_control_api::cluster::changed::Of;

fn changed(events: &[What]) -> Vec<(Of, String, bool)> {
    events
        .iter()
        .filter_map(|what| match what {
            What::Changed(changed) => Some((changed.of(), changed.id.clone(), changed.gone)),
            _ => None,
        })
        .collect()
}

#[test]
fn ten_machines_removed_together_are_ten_events() {
    let before = State::from(virtax_cluster::proto::State {
        machines: (0..10)
            .map(|at| Placed {
                id: format!("mch_{at}"),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    });
    let events = differences(&before, &State::default());
    let removed = events
        .iter()
        .filter(|what| matches!(what, What::MachineRemoved(_)))
        .count();
    assert_eq!(removed, 10);
}

#[test]
fn every_kind_of_thing_says_when_it_is_made_changed_or_gone() {
    let certificate = |state: i32| KeptCertificate {
        certificate: Some(Certificate {
            id: String::from("crt_1"),
            state,
            ..Default::default()
        }),
        ..Default::default()
    };
    let before = State::from(virtax_cluster::proto::State {
        certificates: vec![certificate(0)],
        hosts: vec![Host {
            id: String::from("hst_1"),
            ..Default::default()
        }],
        zones: vec![Zone {
            id: String::from("zon_1"),
            ..Default::default()
        }],
        ports: vec![PublicPort {
            id: String::from("prt_1"),
            ..Default::default()
        }],
        stores: vec![KeptStore {
            store: Some(virtax_machine::proto::SecretStore {
                id: String::from("sto_1"),
                ..Default::default()
            }),
            ..Default::default()
        }],
        ..Default::default()
    });
    let mut after = before.clone();
    after.certificates = vec![certificate(1)];
    after.hosts[0].resolves = true;
    after.zones[0].delegated = true;
    after.ports.clear();
    after.stores[0]
        .sealed
        .insert(String::from("token"), vec![1, 2, 3]);
    after.gateways.push(KeptGateway {
        gateway: Some(Gateway {
            id: String::from("gtw_1"),
            ..Default::default()
        }),
        ..Default::default()
    });
    after
        .control_builds
        .insert(String::from("ctl-0"), String::from("b-2"));
    let mut seen = changed(&differences(&before, &after));
    seen.sort_by_key(|(of, id, _)| (*of as i32, id.clone()));
    assert_eq!(
        seen,
        [
            (Of::Port, String::from("prt_1"), true),
            (Of::Gateway, String::from("gtw_1"), false),
            (Of::Host, String::from("hst_1"), false),
            (Of::Zone, String::from("zon_1"), false),
            (Of::Certificate, String::from("crt_1"), false),
            (Of::Store, String::from("sto_1"), false),
            (Of::Node, String::from("ctl-0"), false),
        ]
    );
}

fn said(before: &State, change: impl FnOnce(&mut State)) -> Vec<What> {
    let mut after = before.clone();
    change(&mut after);
    differences(before, &after)
}

fn changed_of(events: &[What], of: Of, id: &str) -> bool {
    changed(events)
        .iter()
        .any(|(kind, said, gone)| *kind == of && said == id && !gone)
}

fn everything() -> State {
    let mut member = virtax_cluster::proto::Member {
        node: Some(virtax_cluster::proto::Learner {
            kind: Some(virtax_cluster::proto::learner::Kind::Worker(
                virtax_cluster::proto::Worker {
                    name: String::from("worker-0"),
                    ..Default::default()
                },
            )),
        }),
        ..Default::default()
    };
    member.set_membership(virtax_cluster::proto::Membership::Serving);
    let mut state = State::from(virtax_cluster::proto::State {
        members: vec![member],
        machines: vec![Placed {
            id: String::from("mch_1"),
            on: Some(String::from("worker-0")),
            ..Default::default()
        }],
        networks: vec![virtax_machine::proto::Network {
            id: String::from("net_1"),
            ..Default::default()
        }],
        points: vec![virtax_machine::proto::Point {
            id: String::from("pnt_1"),
            ..Default::default()
        }],
        ports: vec![PublicPort {
            id: String::from("prt_1"),
            ..Default::default()
        }],
        gateways: vec![KeptGateway {
            gateway: Some(Gateway {
                id: String::from("gtw_1"),
                ..Default::default()
            }),
            ..Default::default()
        }],
        hosts: vec![Host {
            id: String::from("hst_1"),
            ..Default::default()
        }],
        zones: vec![Zone {
            id: String::from("zon_1"),
            ..Default::default()
        }],
        certificates: vec![KeptCertificate {
            certificate: Some(Certificate {
                id: String::from("crt_1"),
                ..Default::default()
            }),
            ..Default::default()
        }],
        ..Default::default()
    });
    let Ok(_) = state.put::<Disks>(virtax_machine::proto::Disk {
        id: String::from("dsk_1"),
        ..Default::default()
    });
    state
}

/// Changes the one disk of `state`, as a change of it writes it in place.
fn disk(state: &mut State, change: impl FnOnce(&mut virtax_machine::proto::Disk)) {
    let mut disk = state
        .table::<Disks>()
        .get(&String::from("dsk_1"))
        .cloned()
        .expect("the disk");
    change(&mut disk);
    let Ok(_) = state.put::<Disks>(disk);
}

type Case = (Of, &'static str, Box<dyn FnOnce(&mut State)>);

#[test]
fn a_change_of_any_part_of_a_thing_is_said() {
    let state = everything();
    let cases: Vec<Case> = vec![
        (
            Of::Port,
            "prt_1",
            Box::new(|s| s.ports[0].from.push(String::from("10.0.0.0/8"))),
        ),
        (
            Of::Port,
            "prt_1",
            Box::new(|s| s.ports[0].to = Some(Default::default())),
        ),
        (
            Of::Gateway,
            "gtw_1",
            Box::new(|s| {
                s.gateways[0]
                    .gateway
                    .as_mut()
                    .unwrap()
                    .from
                    .push(String::from("10.0.0.0/8"))
            }),
        ),
        (Of::Host, "hst_1", Box::new(|s| s.hosts[0].resolves = true)),
        (Of::Host, "hst_1", Box::new(|s| s.hosts[0].ready = true)),
        (Of::Zone, "zon_1", Box::new(|s| s.zones[0].delegated = true)),
        (
            Of::Zone,
            "zon_1",
            Box::new(|s| s.zones[0].records.push(Default::default())),
        ),
        (
            Of::Certificate,
            "crt_1",
            Box::new(|s| s.certificates[0].certificate.as_mut().unwrap().state = 2),
        ),
        (
            Of::Certificate,
            "crt_1",
            Box::new(|s| s.certificates[0].renewing = true),
        ),
        (
            Of::Certificate,
            "crt_1",
            Box::new(|s| s.certificates[0].chain = String::from("renewed")),
        ),
        (
            Of::Node,
            "worker-0",
            Box::new(|s| s.members[0].cpus = Some(64)),
        ),
        (
            Of::Node,
            "worker-0",
            Box::new(|s| s.members[0].build = Some(String::from("b-2"))),
        ),
        (
            Of::Disk,
            "dsk_1",
            Box::new(|s| disk(s, |d| d.failed = Some(String::from("gone")))),
        ),
        (Of::Disk, "dsk_1", Box::new(|s| disk(s, |d| d.size = 2))),
        (
            Of::Disk,
            "dsk_1",
            Box::new(|s| disk(s, |d| d.name = String::from("data"))),
        ),
        (
            Of::Network,
            "net_1",
            Box::new(|s| s.networks[0].name = String::from("front")),
        ),
        (
            Of::Point,
            "pnt_1",
            Box::new(|s| s.points[0].name = String::from("before")),
        ),
        (
            Of::Machine,
            "mch_1",
            Box::new(|s| s.machines[0].shape = Some(Default::default())),
        ),
        (
            Of::Machine,
            "mch_1",
            Box::new(|s| s.machines[0].waiting = Some(String::from("its image"))),
        ),
        (
            Of::Machine,
            "mch_1",
            Box::new(|s| s.machines[0].moving = Some(String::from("worker-1"))),
        ),
        (
            Of::Machine,
            "mch_1",
            Box::new(|s| s.machines[0].name = String::from("web")),
        ),
    ];
    for (at, (of, id, change)) in cases.into_iter().enumerate() {
        assert!(
            changed_of(&said(&state, change), of, id),
            "case {at}: {of:?} {id}"
        );
    }
}

#[test]
fn a_node_s_membership_placement_and_leaving_and_a_machine_s_move_are_said() {
    let state = everything();
    let events = said(&state, |s| {
        s.members[0].set_membership(virtax_cluster::proto::Membership::Draining);
        s.members[0].set_placement(virtax_cluster::proto::Placement::Excluded);
        s.machines[0].on = Some(String::from("worker-1"));
    });
    assert!(
        events
            .iter()
            .any(|what| matches!(what, What::NodeMembership(_)))
    );
    assert!(
        events
            .iter()
            .any(|what| matches!(what, What::NodePlacement(_)))
    );
    assert!(
        events
            .iter()
            .any(|what| matches!(what, What::MachineMoved(_)))
    );
    let left = said(&state, |s| s.members.clear());
    assert!(left.iter().any(|what| matches!(what, What::NodeLeft(_))));
}

#[test]
fn everything_removed_says_gone() {
    let state = everything();
    let events = changed(&differences(&state, &State::default()));
    for (of, id) in [
        (Of::Port, "prt_1"),
        (Of::Gateway, "gtw_1"),
        (Of::Host, "hst_1"),
        (Of::Zone, "zon_1"),
        (Of::Certificate, "crt_1"),
    ] {
        assert!(
            events
                .iter()
                .any(|(kind, said, gone)| *kind == of && said == id && *gone),
            "{of:?}"
        );
    }
}

#[test]
fn a_credential_says_when_it_is_made_changed_or_gone_and_never_its_password() {
    let kept = |username: &str, sealed: Vec<u8>| virtax_cluster::proto::KeptCredential {
        credential: Some(virtax_machine::proto::RegistryCredential {
            id: String::from("rgc_1"),
            username: String::from(username),
            ..Default::default()
        }),
        sealed,
    };
    let none = State::default();
    let one = State::from(virtax_cluster::proto::State {
        credentials: vec![kept("laur", vec![1, 2, 3])],
        ..Default::default()
    });
    let other = State::from(virtax_cluster::proto::State {
        credentials: vec![kept("laur", vec![4, 5, 6])],
        ..Default::default()
    });
    let renamed = State::from(virtax_cluster::proto::State {
        credentials: vec![kept("bot", vec![1, 2, 3])],
        ..Default::default()
    });
    for (before, after, gone) in [
        (&none, &one, false),
        (&one, &other, false),
        (&one, &renamed, false),
        (&one, &none, true),
    ] {
        let events = differences(before, after);
        assert_eq!(
            changed(&events),
            [(Of::Credential, String::from("rgc_1"), gone)]
        );
        let said = format!("{events:?}");
        assert!(
            !said.contains("[1, 2, 3]") && !said.contains("[4, 5, 6]"),
            "{said}"
        );
    }
}

#[test]
fn each_move_or_hibernation_called_off_is_told_once_with_why() {
    use virtax_cluster::proto::{CalledOff, Doing};
    use virtax_control_api::cluster::machine_called_off;
    let off = |doing: Doing, why: &str, times: u64| CalledOff {
        doing: doing.into(),
        why: String::from(why),
        times,
        at: None,
    };
    let before = State::from(virtax_cluster::proto::State {
        machines: vec![Placed {
            id: String::from("mch_1"),
            ..Default::default()
        }],
        ..Default::default()
    });
    let mut after = before.clone();
    after.called_off.insert(
        String::from("mch_1"),
        off(Doing::Hibernation, "its state could not be saved", 1),
    );
    let told: Vec<_> = differences(&before, &after)
        .into_iter()
        .filter_map(|what| match what {
            What::MachineCalledOff(off) => Some((off.machine.clone(), off.doing(), off.why)),
            _ => None,
        })
        .collect();
    assert_eq!(
        told,
        [(
            String::from("mch_1"),
            machine_called_off::Doing::Hibernation,
            String::from("its state could not be saved")
        )]
    );
    assert!(
        !differences(&after, &after)
            .iter()
            .any(|what| matches!(what, What::MachineCalledOff(_))),
        "nothing new is not told again"
    );
    let mut again = after.clone();
    again.called_off.insert(
        String::from("mch_1"),
        off(Doing::Move, "the other worker is full", 2),
    );
    let told: Vec<_> = differences(&after, &again)
        .into_iter()
        .filter_map(|what| match what {
            What::MachineCalledOff(off) => Some((off.doing(), off.why)),
            _ => None,
        })
        .collect();
    assert_eq!(
        told,
        [(
            machine_called_off::Doing::Move,
            String::from("the other worker is full")
        )]
    );
}

/// Disks made out of the order of their ids, several changed in one change:
/// their events come as `paired` gave them on lists, those changed by id,
/// then those gone by id, whatever order the disks were made in.
#[test]
fn several_disks_changed_at_once_are_told_by_id_whatever_order_they_were_made_in() {
    use virtax_control_api::cluster::{Changed, DiskCreated, DiskReady, DiskRemoved};
    let mut before = State::default();
    for id in ["dsk_c", "dsk_a", "dsk_e", "dsk_b"] {
        let Ok(_) = before.put::<Disks>(virtax_machine::proto::Disk {
            id: String::from(id),
            ..Default::default()
        });
    }
    let mut after = before.clone();
    after.update::<Disks, _>(&String::from("dsk_c"), |disk| disk.ready = true);
    after.update::<Disks, _>(&String::from("dsk_a"), |disk| disk.size = 2);
    after.delete::<Disks>(&String::from("dsk_e"));
    after.delete::<Disks>(&String::from("dsk_b"));
    for id in ["dsk_d", "dsk_aa"] {
        let Ok(_) = after.put::<Disks>(virtax_machine::proto::Disk {
            id: String::from(id),
            ..Default::default()
        });
    }
    let told: Vec<What> = differences(&before, &after)
        .into_iter()
        .filter(|what| {
            matches!(
                what,
                What::DiskCreated(_) | What::DiskReady(_) | What::DiskRemoved(_)
            ) || matches!(what, What::Changed(changed) if changed.of() == Of::Disk)
        })
        .collect();
    let disk = String::from;
    assert_eq!(
        told,
        [
            What::Changed(Changed {
                of: Of::Disk as i32,
                id: disk("dsk_a"),
                gone: false,
            }),
            What::DiskCreated(DiskCreated {
                disk: disk("dsk_aa")
            }),
            What::DiskReady(DiskReady {
                disk: disk("dsk_c")
            }),
            What::DiskCreated(DiskCreated {
                disk: disk("dsk_d")
            }),
            What::DiskRemoved(DiskRemoved {
                disk: disk("dsk_b")
            }),
            What::DiskRemoved(DiskRemoved {
                disk: disk("dsk_e")
            }),
        ]
    );
}
