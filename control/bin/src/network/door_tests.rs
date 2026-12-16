use super::*;
use crate::api::lagging::Lagging;
use virtax_cluster::proto;
use virtax_cluster::state::State;
use virtax_machine::proto as model;

fn at(rules: u32) -> Lagging {
    Lagging::level(State::from(proto::State {
        rules,
        ..Default::default()
    }))
}

fn evpn(import: &[&str]) -> model::Extern {
    model::Extern {
        kind: Some(model::extern_::Kind::Evpn(model::Evpn {
            vni: 10_042,
            import: import.iter().map(|target| String::from(*target)).collect(),
            export: vec![String::from("65000:2")],
        })),
    }
}

fn retarget(network: &str, kind: Option<model::extern_change::Kind>) -> UpdateRequest {
    UpdateRequest {
        network: String::from(network),
        described: None,
        extern_: Some(model::ExternChange { kind }),
    }
}

fn import(targets: &[&str]) -> Option<model::extern_change::Kind> {
    Some(model::extern_change::Kind::Evpn(model::EvpnChange {
        import: Some(model::Targets {
            targets: targets.iter().map(|target| String::from(*target)).collect(),
        }),
        export: None,
    }))
}

fn not_agreed(status: &Status) -> virtax_control_api::machine::RulesNotAgreed {
    assert_eq!(status.code(), tonic::Code::Unavailable, "{status:?}");
    virtax_program::failure_detail(status, "virtax.control.machine.RulesNotAgreed")
        .expect("the rules not agreed, in its detail")
}

fn names(status: &Status, name: &str) -> bool {
    virtax_program::failure_detail::<model::NoRangeGiven>(status, name).is_some()
}

#[tokio::test]
async fn below_the_seventh_rules_the_door_refuses_a_connected_create_and_update_and_proposes_nothing()
 {
    let door = at(6);
    let controls = [String::from("ctl-0")];
    let refused = connected(
        &door,
        &controls,
        "10.64.0.0/10",
        CreateRequest {
            described: None,
            range: Some(String::from("172.16.4.0/24")),
            extern_: Some(evpn(&["65000:1"])),
        },
    )
    .await
    .expect_err("refused");
    assert_eq!(not_agreed(&refused).needs, 7);
    let made: model::Network = door
        .propose(Change::CreateNetwork(CreateNetwork {
            id: String::from("net_own"),
            ..Default::default()
        }))
        .await
        .expect("a network of the cluster's own");
    let before = door.state().encode();
    let refused = updated(&door, &controls, retarget(&made.id, import(&["65000:9"])))
        .await
        .expect_err("refused");
    assert_eq!(not_agreed(&refused).needs, 7);
    assert!(
        door.state().encode() == before,
        "nothing proposed: no network made or changed"
    );
    let networks: Vec<String> = door
        .state()
        .table::<virtax_cluster::state::Networks>()
        .in_order()
        .map(|network| network.id.clone())
        .collect();
    assert_eq!(networks, ["net_own"], "no connected network made");
}

#[tokio::test]
async fn from_the_seventh_rules_a_change_of_targets_is_judged_where_it_comes_in_never_as_malformed()
{
    let door = at(7);
    let controls = [String::from("ctl-0")];
    let made = connected(
        &door,
        &controls,
        "10.64.0.0/10",
        CreateRequest {
            described: None,
            range: Some(String::from("172.16.4.0/24")),
            extern_: Some(evpn(&["65000:1"])),
        },
    )
    .await
    .expect("connected");
    let before = door.state().encode();
    for (kind, failure) in [
        (import(&[]), "virtax.machine.NoTargets"),
        (import(&["nope"]), "virtax.machine.NotATarget"),
    ] {
        let refused = updated(&door, &controls, retarget(&made.id, kind))
            .await
            .expect_err("refused");
        assert!(names(&refused, failure), "{refused:?}");
    }
    assert!(
        door.state().encode() == before,
        "nothing proposed for a wrong form"
    );
    let same: model::Network = updated(&door, &controls, retarget(&made.id, None))
        .await
        .expect("a change of no kind gives neither list");
    let Some(model::extern_seen::Kind::Evpn(evpn)) = same.extern_.and_then(|extern_| extern_.kind)
    else {
        panic!("still connected");
    };
    assert_eq!(evpn.import, ["65000:1"], "its targets stay as they were");
}
