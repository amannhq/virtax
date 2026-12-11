use super::*;

fn apply(state: &mut State, change: proto::Change) -> Outcome {
    apply_to(state, change)
}

/// A machine stopped and wanted running from the hidden point `h`, which
/// failed, and `carried`: the points that carry it, put in that order.
fn waiting_on_a_failed_point(carried: &[&str]) -> State {
    let mut machine = proto::Placed {
        id: String::from("m"),
        from: Some(String::from("h")),
        ..Default::default()
    };
    machine.set_phase(Phase::Stopped);
    machine.set_wanted(Phase::Running);
    let point = |id: &str| model::Point {
        id: String::from(id),
        of: String::from("m"),
        ready: true,
        ..Default::default()
    };
    let mut points: Vec<model::Point> = carried.iter().map(|id| point(id)).collect();
    points.sort_by(|a, b| a.id.cmp(&b.id));
    points.push(model::Point {
        failed: Some(String::from("its worker lost it")),
        ready: false,
        ..point("h")
    });
    let mut state = crate::state::points::holding(
        proto::State {
            machines: vec![machine],
            ..Default::default()
        },
        points,
        [],
    );
    for point in carried {
        let _ = state.put::<Carried>(CarriedPoint::new(String::from(*point), String::from("h")));
    }
    state
}

fn leader_elected() -> proto::Change {
    proto::Change {
        change: Some(Change::LeaderElected(proto::LeaderElected {
            node: String::from("ctl-0"),
        })),
    }
}

#[test]
fn a_machine_whose_failed_point_several_points_carry_is_stopped_with_the_same_words_on_every_node()
{
    let mut first = waiting_on_a_failed_point(&["p-a", "p-b", "p-c", "p-d"]);
    let mut second = waiting_on_a_failed_point(&["p-d", "p-c", "p-b", "p-a"]);
    assert_eq!(
        first, second,
        "the two states are the same before the change"
    );
    apply(&mut first, leader_elected());
    apply(&mut second, leader_elected());
    assert_eq!(
        first, second,
        "the same change makes the same state of two equal states, whatever order their tables were filled in"
    );
    let why = first.machines[0]
        .called_off
        .as_ref()
        .map(|called_off| called_off.why.clone());
    assert_eq!(
        why.as_deref(),
        Some("its point p-a failed: its worker lost it"),
        "the machine names the smallest point that carries the one it was to start from"
    );
}
