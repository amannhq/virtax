use super::*;
use virtax_cluster::proto::KeptGateway;
use virtax_cluster::state::{Gateways, State};

#[test]
fn gateways_are_listed_in_the_order_they_were_made_not_by_id() {
    let mut state = State::default();
    for id in ["gtw_c", "gtw_a", "gtw_b"] {
        let Ok(_) = state.put::<Gateways>(KeptGateway {
            gateway: Some(Gateway {
                id: id.to_owned(),
                range: "edge".to_owned(),
                ..Default::default()
            }),
            host_key: vec![1],
        });
    }
    let ids: Vec<String> = listed(&state, &ListRequest::default())
        .into_iter()
        .map(|gateway| gateway.id)
        .collect();
    assert_eq!(ids, ["gtw_c", "gtw_a", "gtw_b"]);
}
