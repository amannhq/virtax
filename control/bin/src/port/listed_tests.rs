use super::*;
use virtax_cluster::proto::Target;
use virtax_cluster::state::{Ports, State};

fn port(id: &str, machine: &str) -> PublicPort {
    PublicPort {
        id: id.to_owned(),
        range: "edge".to_owned(),
        to: Some(Target {
            machine: machine.to_owned(),
            net: "eth0".to_owned(),
            port: 80,
        }),
        ..Default::default()
    }
}

fn ids(ports: Vec<PublicPort>) -> Vec<String> {
    ports.into_iter().map(|port| port.id).collect()
}

#[test]
fn ports_are_listed_in_the_order_they_were_allocated_not_by_id() {
    let mut state = State::default();
    for (id, machine) in [("prt_c", "mch_1"), ("prt_a", "mch_2"), ("prt_b", "mch_1")] {
        let Ok(_) = state.put::<Ports>(port(id, machine));
    }
    assert_eq!(
        ids(listed(&state, &ListRequest::default())),
        ["prt_c", "prt_a", "prt_b"]
    );
    let of_one = ListRequest {
        machine: Some("mch_1".to_owned()),
        ..Default::default()
    };
    assert_eq!(ids(listed(&state, &of_one)), ["prt_c", "prt_b"]);
}
