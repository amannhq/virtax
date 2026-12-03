use super::*;

fn member(name: &str, applies: Option<(u32, u32)>, alive: bool) -> proto::Member {
    let mut member = proto::Member {
        node: Some(proto::Learner {
            kind: Some(proto::learner::Kind::Worker(proto::Worker {
                name: String::from(name),
                ..Default::default()
            })),
        }),
        applies: applies.map(|(from, to)| Applies { from, to }),
        ..Default::default()
    };
    member.set_health(match alive {
        true => proto::Health::Alive,
        false => proto::Health::Dead,
    });
    member
}

fn cluster(control: (u32, u32), members: Vec<proto::Member>) -> (proto::State, Vec<String>) {
    let mut state = proto::State {
        members,
        ..Default::default()
    };
    state.control_applies.insert(
        String::from("ctl-0"),
        Applies {
            from: control.0,
            to: control.1,
        },
    );
    (state, vec![String::from("ctl-0")])
}

#[test]
fn a_cluster_whose_nodes_all_apply_the_first_rules_has_nothing_to_raise() {
    let (state, controls) = cluster((1, 1), vec![member("w1", Some((1, 1)), true)]);
    assert_eq!(crate::rules_of(&state), 1);
    assert_eq!(raise(&state, &controls), None);
    assert_eq!(raisable(&state, &controls), None);
}

#[test]
fn when_every_node_applies_newer_rules_they_can_be_raised_to_the_newest_all_apply() {
    let (state, controls) = cluster(
        (1, 3),
        vec![
            member("w1", Some((1, 2)), true),
            member("w2", Some((2, 3)), true),
        ],
    );
    assert_eq!(raisable(&state, &controls), Some(2));
    let raise = raise(&state, &controls).expect("a raise to 3 waits");
    assert_eq!(raise.to, 3);
    assert_eq!(
        raise.waits_for,
        [Waiting {
            node: String::from("w1"),
            applies: Some(Applies { from: 1, to: 2 })
        }]
    );
}

#[test]
fn a_member_that_is_down_holds_the_raise_back_and_shows_nothing_it_applies() {
    let (state, controls) = cluster(
        (1, 2),
        vec![
            member("w1", Some((1, 2)), true),
            member("w2", Some((1, 2)), false),
        ],
    );
    assert_eq!(raisable(&state, &controls), None);
    assert_eq!(
        raise(&state, &controls).map(|raise| raise.waits_for),
        Some(vec![Waiting {
            node: String::from("w2"),
            applies: None
        }])
    );
}

#[test]
fn a_control_node_that_has_not_said_holds_the_raise_back() {
    let (mut state, controls) = cluster((1, 2), vec![member("w1", Some((1, 2)), true)]);
    state.control_applies.clear();
    assert_eq!(raisable(&state, &controls), None);
}

#[test]
fn rules_already_agreed_are_not_raised_to_again() {
    let (mut state, controls) = cluster((1, 2), vec![member("w1", Some((1, 2)), true)]);
    state.rules = 2;
    assert_eq!(raisable(&state, &controls), None);
    assert_eq!(raise(&state, &controls), None);
}

#[test]
fn a_node_that_no_longer_applies_the_older_rules_still_counts_for_the_newer() {
    let (state, controls) = cluster((2, 3), vec![member("w1", Some((1, 3)), true)]);
    assert_eq!(raisable(&state, &controls), Some(3));
}
