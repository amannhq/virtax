use super::*;
use event::What;
use virtax_cluster::proto::{
    Certificate, Gateway, Host, KeptCertificate, KeptGateway, KeptStore, Placed, PublicPort, Zone,
};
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
    let before = State {
        machines: (0..10)
            .map(|at| Placed {
                id: format!("mch_{at}"),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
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
    let before = State {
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
    };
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
