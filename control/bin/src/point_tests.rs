use virtax_cluster::proto;
use virtax_cluster::state::{Points, State};
use virtax_control_api::point::ListRequest;
use virtax_machine::proto::Point;

use super::{got, listed, readied};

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

fn held(points: &[(&str, bool)]) -> State {
    let mut state = State::from(proto::State::default());
    for (id, ready) in points {
        let Ok(_) = state.put::<Points>(Point {
            id: String::from(*id),
            ready: *ready,
            ..Default::default()
        });
    }
    state
}

#[test]
fn a_point_is_got_from_the_points_the_state_holds() {
    let state = held(&[("pnt_c", false), ("pnt_a", true)]);
    assert_eq!(
        got(&state, "pnt_a").map(|point| point.ready).ok(),
        Some(true)
    );
    assert_eq!(
        got(&state, "pnt_b").map_err(|status| status.code()).err(),
        Some(tonic::Code::NotFound)
    );
}

#[test]
fn waiting_for_a_point_ends_once_the_state_holds_it_ready_or_holds_it_not() {
    let state = held(&[("pnt_c", false), ("pnt_a", true)]);
    assert_eq!(
        readied(&state, "pnt_a")
            .and_then(Result::ok)
            .map(|point| point.id),
        Some(String::from("pnt_a"))
    );
    assert!(
        readied(&state, "pnt_c").is_none(),
        "not ready yet: it waits"
    );
    assert_eq!(
        readied(&state, "pnt_b").and_then(|got| got.err().map(|status| status.code())),
        Some(tonic::Code::NotFound)
    );
}
