use super::*;

fn built(node: &str, build: &str) -> proto::Change {
    proto::Change {
        change: Some(Change::Built(proto::Built {
            node: String::from(node),
            build: String::from(build),
            applies: None,
        })),
    }
}

#[test]
fn a_node_s_build_is_kept_on_its_member_or_with_the_control_nodes() {
    let mut state = proto::State::default();
    apply(
        &mut state,
        proto::Change {
            change: Some(Change::Join(proto::JoinNode {
                name: String::from("w1"),
                at: String::from("10.0.0.1"),
                kind: proto::NodeKind::Worker as i32,
            })),
        },
    );
    apply(&mut state, built("w1", "abc"));
    apply(&mut state, built("ctl-0", "def"));
    assert_eq!(state.members[0].build.as_deref(), Some("abc"));
    assert_eq!(
        state.control_builds.get("ctl-0").map(String::as_str),
        Some("def")
    );
    apply(&mut state, built("w1", "ghi"));
    assert_eq!(state.members[0].build.as_deref(), Some("ghi"));
}

fn telling(node: &str, from: u32, to: u32) -> proto::Change {
    proto::Change {
        change: Some(Change::Built(proto::Built {
            node: String::from(node),
            build: String::from("b"),
            applies: Some(proto::Applies { from, to }),
        })),
    }
}

#[test]
fn what_a_node_s_build_applies_is_kept_beside_its_build_and_an_older_build_saying_nothing_leaves_it()
 {
    let mut state = proto::State::default();
    apply(
        &mut state,
        proto::Change {
            change: Some(Change::Join(proto::JoinNode {
                name: String::from("w1"),
                at: String::from("10.0.0.1"),
                kind: proto::NodeKind::Worker as i32,
            })),
        },
    );
    apply(&mut state, telling("w1", 1, 2));
    apply(&mut state, telling("ctl-0", 1, 3));
    assert_eq!(
        state.members[0].applies,
        Some(proto::Applies { from: 1, to: 2 })
    );
    assert_eq!(
        state.control_applies.get("ctl-0"),
        Some(&proto::Applies { from: 1, to: 3 })
    );
    apply(&mut state, built("w1", "older"));
    assert_eq!(
        state.members[0].applies,
        Some(proto::Applies { from: 1, to: 2 })
    );
    assert_eq!(
        crate::rules_of(&state),
        1,
        "a state that names no rules is at the first"
    );
}
