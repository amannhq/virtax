//! A whole state listing two rows of one key in a kind held as a table:
//! never taken in, and the node says why.

use openraft::type_config::alias::CommittedLeaderIdOf;
use openraft::vote::RaftLeaderId;

use super::*;
use crate::proto;

/// A whole agreed state written out with two accounts of one issuer: only
/// bytes can say that, as no table holds it.
fn twice() -> Vec<u8> {
    let mut whole = State::from(proto::State {
        rules: 4,
        ..Default::default()
    })
    .encode();
    for credential in [1u8, 2] {
        prost::encoding::message::encode(
            24,
            &proto::AcmeAccount {
                issuer: String::from("le"),
                directory: String::from("https://x.example/d"),
                credentials: vec![credential],
            },
            &mut whole,
        );
    }
    whole
}

#[tokio::test]
async fn a_snapshot_listing_two_rows_of_one_key_is_set_aside_and_holds_the_node_in_words() {
    let directory = tempfile::tempdir().expect("a directory");
    let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
    let mut machine = Machine::open(&directory.path().join("state.sqlite"), &mut log)
        .await
        .expect("the state opens");
    let before = machine.shared().current().state;
    let meta = SnapshotMetaOf::<Types> {
        last_log_id: Some(LogIdOf::<Types>::new(
            CommittedLeaderIdOf::<Types>::new(1, 1),
            10,
        )),
        last_membership: StoredMembershipOf::<Types>::default(),
    };
    machine
        .install_snapshot(&meta, twice().into())
        .await
        .expect("taken, set aside, not failed");
    let held = machine.shared().held().expect("the node is held");
    assert!(held.contains("two rows of key"), "in words: {held}");
    assert!(machine.set_aside.is_some(), "the snapshot is kept aside");
    assert!(
        *machine.shared().current().state == *before,
        "the state is not replaced"
    );
}

#[tokio::test]
async fn a_kept_state_listing_two_rows_of_one_key_is_not_opened_and_says_why() {
    let directory = tempfile::tempdir().expect("a directory");
    let path = directory.path().join("state.sqlite");
    {
        let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
        drop(Machine::open(&path, &mut log).await.expect("made"));
    }
    rusqlite::Connection::open(&path)
        .expect("opened")
        .execute(
            "INSERT INTO kept (one, applied, membership, state) VALUES (1, 'null', ?1, ?2)
             ON CONFLICT (one) DO UPDATE SET state = ?2",
            rusqlite::params![
                serde_json::to_string(&StoredMembershipOf::<Types>::default()).expect("written"),
                twice()
            ],
        )
        .expect("written");
    let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
    let refused = Machine::open(&path, &mut log)
        .await
        .err()
        .expect("not opened");
    assert!(
        refused.to_string().contains("two rows of key")
            && refused.to_string().contains("a person must look"),
        "says why: {refused}"
    );
}
