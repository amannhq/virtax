use super::*;

fn change(change: Change) -> proto::Change {
    proto::Change {
        change: Some(change),
    }
}

fn evpn() -> model::Extern {
    model::Extern {
        kind: Some(model::extern_::Kind::Evpn(model::Evpn {
            vni: 10042,
            import: vec![String::from("65000:1")],
            export: vec![String::from("65000:2")],
        })),
    }
}

fn refused_as_not_known(outcome: &Outcome) {
    let Outcome::Refused(refusal) = outcome else {
        panic!("done: {outcome:?}");
    };
    assert_eq!(refusal.detail_type, "virtax.cluster.Malformed");
    let detail: proto::Malformed = refusal.decode().expect("its detail");
    assert_eq!(
        detail.what,
        "a network connected to a fabric, which the cluster's rules do not know yet"
    );
}

#[test]
fn a_network_is_not_made_connected_nor_changed_so_below_the_rules_that_know_it_and_nothing_changes()
{
    for rules in [5, 6] {
        let mut state = State::from(proto::State {
            rules,
            ..Default::default()
        });
        let before = state.encode();
        refused_as_not_known(&apply_to(
            &mut state,
            change(Change::CreateNetwork(proto::CreateNetwork {
                id: String::from("n-1"),
                range: Some(String::from("172.16.4.0/24")),
                extern_: Some(evpn()),
                ..Default::default()
            })),
        ));
        refused_as_not_known(&apply_to(
            &mut state,
            change(Change::CreateNetwork(proto::CreateNetwork {
                id: String::from("n-1"),
                own: Some(String::from("10.64.0.0/10")),
                ..Default::default()
            })),
        ));
        assert!(state.encode() == before, "rules {rules}: nothing was made");
        let Outcome::Done(_) = apply_to(
            &mut state,
            change(Change::CreateNetwork(proto::CreateNetwork {
                id: String::from("n-2"),
                ..Default::default()
            })),
        ) else {
            panic!("a network of the cluster's own is made as ever");
        };
        let made = state.encode();
        refused_as_not_known(&apply_to(
            &mut state,
            change(Change::UpdateNetwork(proto::UpdateNetwork {
                network: String::from("n-2"),
                described: None,
                extern_: Some(model::ExternChange {
                    kind: Some(model::extern_change::Kind::Evpn(model::EvpnChange {
                        import: Some(model::Targets {
                            targets: vec![String::from("65000:9")],
                        }),
                        export: None,
                    })),
                }),
            })),
        ));
        assert!(state.encode() == made, "rules {rules}: nothing was changed");
    }
}
