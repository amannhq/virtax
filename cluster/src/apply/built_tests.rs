use super::*;

fn built(node: &str, build: &str) -> proto::Change {
    proto::Change {
        change: Some(Change::Built(proto::Built {
            node: String::from(node),
            build: String::from(build),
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
