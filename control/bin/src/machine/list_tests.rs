use virtax_cluster::proto::{self, Placed};
use virtax_control_api::machine::ListRequest;

use super::listed;

fn on(id: &str, worker: &str) -> Placed {
    Placed {
        id: id.to_owned(),
        on: Some(worker.to_owned()),
        ..Default::default()
    }
}

fn ids(machines: &[Placed]) -> Vec<&str> {
    machines.iter().map(|machine| machine.id.as_str()).collect()
}

#[test]
fn the_list_answers_the_machines_in_the_order_they_were_made_not_by_id() {
    let state = crate::machines_held::with(
        proto::State::default(),
        [on("mch_z", "w1"), on("mch_m", "w2"), on("mch_a", "w1")],
    );
    assert_eq!(
        ids(&listed(&state, &ListRequest::default())),
        ["mch_z", "mch_m", "mch_a"],
        "every machine, as made"
    );
    assert_eq!(
        ids(&listed(
            &state,
            &ListRequest {
                on: Some("w1".to_owned()),
                ..Default::default()
            }
        )),
        ["mch_z", "mch_a"],
        "those on a worker, as made"
    );
}
