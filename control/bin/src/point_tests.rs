use virtax_cluster::proto;
use virtax_cluster::state::{Points, State};
use virtax_control_api::point::ListRequest;
use virtax_machine::proto::Point;

use super::listed;

fn ids(points: &[Point]) -> Vec<&str> {
    points.iter().map(|point| point.id.as_str()).collect()
}

#[test]
fn points_are_listed_in_the_order_the_state_holds_them_whatever_their_ids() {
    let mut state = State::from(proto::State::default());
    for (id, of) in [("pnt_c", "mch_1"), ("pnt_a", "mch_2"), ("pnt_b", "mch_1")] {
        let Ok(_) = state.put::<Points>(Point {
            id: String::from(id),
            of: String::from(of),
            ..Default::default()
        });
    }
    let all = listed(&state, &ListRequest::default());
    assert_eq!(ids(&all.points), ["pnt_c", "pnt_a", "pnt_b"]);
    let of = listed(
        &state,
        &ListRequest {
            of: Some(String::from("mch_1")),
            ..Default::default()
        },
    );
    assert_eq!(ids(&of.points), ["pnt_c", "pnt_b"]);
}
