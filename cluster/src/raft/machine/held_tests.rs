use openraft::entry::RaftEntry;
use openraft::storage::IOFlushed;
use openraft::type_config::alias::CommittedLeaderIdOf;
use openraft::vote::RaftLeaderId;

use super::*;
use crate::proto::{self, change::Change as Kind};
use crate::raft::Proposal;

fn id(index: u64) -> LogIdOf<Types> {
    LogIdOf::<Types>::new(CommittedLeaderIdOf::<Types>::new(1, 7), index)
}

fn entry(index: u64, change: Vec<u8>) -> EntryOf<Types> {
    EntryOf::<Types>::new_normal(
        id(index),
        Proposal {
            from: String::from("ctl-0"),
            change,
            trace: None,
        },
    )
}

fn joined(index: u64) -> EntryOf<Types> {
    entry(
        index,
        proto::Change {
            change: Some(Kind::Join(proto::JoinNode {
                name: format!("w{index}"),
                at: format!("10.0.0.{index}"),
                kind: proto::NodeKind::Worker as i32,
            })),
        }
        .encode_to_vec(),
    )
}

fn raised(index: u64, to: u32) -> EntryOf<Types> {
    entry(
        index,
        proto::Change {
            change: Some(Kind::RaiseRules(proto::RaiseRules { to })),
        }
        .encode_to_vec(),
    )
}

/// A change of a kind no build knows yet: field 999 of the change's oneof.
fn unknown(index: u64) -> EntryOf<Types> {
    let mut bytes = Vec::new();
    prost::encoding::encode_key(999, prost::encoding::WireType::Varint, &mut bytes);
    prost::encoding::encode_varint(1, &mut bytes);
    entry(index, bytes)
}

fn names(state: &State) -> Vec<String> {
    state
        .members
        .iter()
        .filter_map(|member| match member.node.as_ref()?.kind.as_ref()? {
            proto::learner::Kind::Worker(worker) => Some(worker.name.clone()),
            proto::learner::Kind::Ingress(_) => None,
        })
        .collect()
}

const FIRST: proto::Applies = proto::Applies { from: 1, to: 1 };
const NEWER: proto::Applies = proto::Applies { from: 1, to: 2 };

async fn written(log: &mut Log, entries: Vec<EntryOf<Types>>) {
    let last = entries.last().map(|entry| entry.log_id).expect("entries");
    log.append(entries, IOFlushed::noop())
        .await
        .expect("appended");
    log.save_committed(Some(last)).await.expect("committed");
}

#[tokio::test]
async fn a_node_whose_build_cannot_follow_a_raise_applies_nothing_from_it_on_and_catches_up_with_a_build_that_can()
 {
    let directory = tempfile::tempdir().expect("a directory");
    let state = directory.path().join("state.sqlite");
    let entries = || vec![joined(1), raised(2, 2), joined(3)];
    {
        let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
        let mut machine = Machine::open_applying(&state, &mut log, FIRST)
            .await
            .expect("the state opens");
        written(&mut log, entries()).await;
        machine
            .apply(tokio_stream::iter(
                entries().into_iter().map(|entry| Ok((entry, None))),
            ))
            .await
            .expect("applied, as far as it can");
        assert_eq!(
            names(&machine.kept.state),
            ["w1"],
            "nothing from the raise on"
        );
        assert_eq!(crate::rules_of(&machine.kept.state), 1);
        assert!(
            machine
                .shared()
                .held()
                .is_some_and(|why| why.contains("rules 2"))
        );
        assert_eq!(machine.shared().current().at, Position(1));
        assert!(
            machine.kept_at.load(Ordering::Acquire) <= 2,
            "the log is kept from the raise on"
        );
    }
    {
        let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
        let machine = Machine::open_applying(&state, &mut log, FIRST)
            .await
            .expect("the state opens");
        assert_eq!(
            names(&machine.kept.state),
            ["w1"],
            "started again on the same build, it is held at the same change"
        );
        assert!(machine.shared().held().is_some());
    }
    {
        let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
        let machine = Machine::open_applying(&state, &mut log, NEWER)
            .await
            .expect("the state opens");
        assert_eq!(
            names(&machine.kept.state),
            ["w1", "w3"],
            "a build that can catches up from where it stopped"
        );
        assert_eq!(crate::rules_of(&machine.kept.state), 2);
        assert_eq!(machine.shared().held(), None);
    }
    {
        let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
        let machine = Machine::open_applying(&state, &mut log, FIRST)
            .await
            .expect("the state opens");
        assert!(
            machine
                .shared()
                .held()
                .is_some_and(|why| why.contains("rules 2")),
            "an older build again is held from the start: the state is at rules it cannot apply"
        );
    }
}

#[tokio::test]
async fn a_change_of_a_kind_the_build_does_not_know_holds_the_node_at_it() {
    let directory = tempfile::tempdir().expect("a directory");
    let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
    let mut machine =
        Machine::open_applying(&directory.path().join("state.sqlite"), &mut log, FIRST)
            .await
            .expect("the state opens");
    let entries = || vec![joined(1), unknown(2), joined(3)];
    written(&mut log, entries()).await;
    machine
        .apply(tokio_stream::iter(
            entries().into_iter().map(|entry| Ok((entry, None))),
        ))
        .await
        .expect("applied, as far as it can");
    assert_eq!(names(&machine.kept.state), ["w1"]);
    assert!(
        machine
            .shared()
            .held()
            .is_some_and(|why| why.contains("does not know"))
    );
}

#[tokio::test]
async fn a_control_node_whose_build_cannot_apply_the_agreed_rules_takes_no_part() {
    let directory = tempfile::tempdir().expect("a directory");
    let keep = directory.path().join("ctl-0");
    std::fs::create_dir_all(&keep).expect("its keep");
    {
        let mut log = Log::open(&keep.join("log")).expect("the log opens");
        let mut machine = Machine::open_applying(
            &keep.join("state.sqlite"),
            &mut log,
            proto::Applies { from: 1, to: 5 },
        )
        .await
        .expect("the state opens");
        machine.kept.state.rules = 5;
        machine.keep().expect("kept as a newer build left it");
    }
    let common: crate::Common = toml::from_str(
        "controls = [{ name = \"ctl-0\", at = \"127.0.0.1\" }]\nkek = \"kek\"\nnode_key = \"node\"",
    )
    .expect("the configuration reads");
    let control = common.controls[0].clone();
    match crate::Cluster::start(crate::Node::Control(control), common, &keep).await {
        Err(crate::Unstarted::Held(why)) => assert!(why.contains("rules 5"), "{why}"),
        Err(other) => panic!("refused for another reason: {other:?}"),
        Ok(_) => panic!("a control node of an older build started on rules it cannot apply"),
    }
}
