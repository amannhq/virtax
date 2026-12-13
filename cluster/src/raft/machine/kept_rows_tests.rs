//! From the raise to the fifth rules a node keeps its state row by row: the
//! first keep after the raise fills the store beside the whole copy and
//! writes the whole copy one last time; a node opened again starts from the
//! store, and a build of the fourth rules started on it is held.

use openraft::storage::{IOFlushed, RaftLogStorage, RaftStateMachine};
use rusqlite::{Connection, OptionalExtension};

use super::fourth_tests::{applied, entries, generated, raise};
use super::{Machine, store_place};
use crate::proto::{self, change::Change as Kind};
use crate::raft::Log;
use crate::state::{Keeper, State};

const FIFTH: proto::Applies = proto::Applies { from: 1, to: 5 };

/// What a build of the fourth rules applies.
const FOURTH: proto::Applies = proto::Applies { from: 1, to: 4 };

fn built(node: &str) -> proto::Change {
    proto::Change {
        change: Some(Kind::Built(proto::Built {
            node: String::from(node),
            build: String::from("b"),
            applies: Some(FIFTH),
        })),
    }
}

/// The log raised to 4, every build said to apply the fifth rules, the
/// raise to 5 and then `after` of the generated changes.
fn raised(after: usize) -> Vec<proto::Change> {
    let mut changes = vec![raise(4), built("ctl-0"), built("w1"), built("w2"), raise(5)];
    changes.extend(generated().into_iter().take(after));
    changes
}

/// A node of `applies` fed `changes` in `directory`, kept once at the end.
async fn kept(directory: &std::path::Path, applies: proto::Applies, changes: &[proto::Change]) {
    let mut log = Log::open(&directory.join("log")).expect("the log opens");
    let mut machine = Machine::open_applying(&directory.join("state.sqlite"), &mut log, applies)
        .await
        .expect("the state opens");
    let entries = entries(changes);
    let last = entries.last().map(|entry| entry.log_id).expect("entries");
    log.append(entries.clone(), IOFlushed::noop())
        .await
        .expect("appended");
    log.save_committed(Some(last)).await.expect("committed");
    let from = machine.kept.applied.as_ref().map_or(0, |id| id.index);
    machine
        .apply(tokio_stream::iter(
            entries
                .into_iter()
                .filter(|entry| entry.log_id.index > from)
                .map(|entry| Ok((entry, None))),
        ))
        .await
        .expect("applied");
    machine.keep().expect("kept");
}

/// The whole copy as the database beside keeps it: its position and state.
fn whole_copy(directory: &std::path::Path) -> (Option<u64>, State) {
    let connection = Connection::open(directory.join("state.sqlite")).expect("opens");
    let (applied, state) = connection
        .query_row("SELECT applied, state FROM kept", [], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
        })
        .optional()
        .expect("reads")
        .expect("a kept row");
    let applied: Option<openraft::type_config::alias::LogIdOf<crate::raft::Types>> =
        serde_json::from_str(&applied).expect("its position");
    (
        applied.map(|id| id.index),
        State::decode(&state).expect("the whole copy reads"),
    )
}

/// Point 5's proof: the first keep after the raise fills the store and writes
/// the whole copy one last time at the same position, both holding the same
/// state; later keeps go to the store alone.
#[tokio::test]
async fn the_first_keep_after_the_raise_fills_the_store_and_the_whole_copy_once_more() {
    let directory = tempfile::tempdir().expect("a directory");
    let first = raised(40);
    kept(directory.path(), FIFTH, &first).await;
    let place = store_place(&directory.path().join("state.sqlite"));
    let (copy_at, copy) = whole_copy(directory.path());
    let (store_at, store) = {
        let keeper = Keeper::open(&place).expect("the store opens");
        keeper.read().expect("reads").expect("holds a state")
    };
    assert_eq!(crate::rules_of(&copy), 5, "the whole copy names rules 5");
    assert_eq!(
        copy_at,
        store_at.applied.as_ref().map(|id| id.index),
        "both at one position"
    );
    assert!(
        store == copy,
        "the store holds what the whole copy holds: {:?}",
        store.differing_tables(&copy)
    );
    assert!(
        store == applied(&first),
        "and that is the state applied: {:?}",
        store.differing_tables(&applied(&first))
    );

    let all = raised(200);
    kept(directory.path(), FIFTH, &all).await;
    let (copy_again_at, _) = whole_copy(directory.path());
    assert_eq!(
        copy_again_at, copy_at,
        "the whole copy is not written again once the store has a position"
    );
    let keeper = Keeper::open(&place).expect("the store opens");
    let (_, store) = keeper.read().expect("reads").expect("holds a state");
    assert!(store == applied(&all), "the store follows every change");
}

/// A node opened again starts from the store, and a build of the fourth
/// rules opened on it is held: the whole copy it reads names rules 5.
#[tokio::test]
async fn a_node_opened_again_starts_from_the_store_and_a_fourth_rules_build_is_held() {
    let directory = tempfile::tempdir().expect("a directory");
    let all = raised(120);
    kept(directory.path(), FIFTH, &all).await;
    {
        let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
        let machine =
            Machine::open_applying(&directory.path().join("state.sqlite"), &mut log, FIFTH)
                .await
                .expect("opens again");
        assert!(
            machine.store.is_some() || machine.keeping.is_some(),
            "the store is used"
        );
        assert!(
            *machine.kept.state == applied(&all),
            "from where it was kept: {:?}",
            machine.kept.state.differing_tables(&applied(&all))
        );
    }
    let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
    let machine = Machine::open_applying(&directory.path().join("state.sqlite"), &mut log, FOURTH)
        .await
        .expect("opens");
    assert!(
        machine
            .shared()
            .held()
            .is_some_and(|why| why.contains("rules 5")),
        "a build of the fourth rules is held"
    );
}

/// `changes` appended to the log of the keep in `directory` past what it
/// holds and committed, applied by no node.
async fn logged(directory: &std::path::Path, changes: &[proto::Change]) {
    let mut log = Log::open(&directory.join("log")).expect("the log opens");
    let last = {
        use openraft::storage::RaftLogStorage as _;
        log.get_log_state().await.expect("its state").last_log_id
    };
    let from = last.map_or(0, |id| id.index);
    let entries: Vec<_> = entries(changes)
        .into_iter()
        .filter(|entry| entry.log_id.index > from)
        .collect();
    let end = entries.last().map(|entry| entry.log_id).expect("entries");
    log.append(entries, IOFlushed::noop())
        .await
        .expect("appended");
    log.save_committed(Some(end)).await.expect("committed");
}

/// A copy of the keep at `from`, file by file, at `to`.
fn copied(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).expect("the copy");
    for entry in std::fs::read_dir(from).expect("listed") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copied(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copied");
        }
    }
}

/// The rollout's replay gate from rules 5: the database beside the store is
/// written for the last time at the raise and the log is purged up to the
/// store, so a replay starts from the store, read as the node reads it at
/// its start; a build of the fourth rules is held at once there.
#[tokio::test]
async fn a_replay_of_a_copy_kept_row_by_row_starts_from_the_store() {
    let directory = tempfile::tempdir().expect("a directory");
    let keep = &directory.path().join("keep");
    std::fs::create_dir_all(keep).expect("the keep");
    kept(keep, FIFTH, &raised(40)).await;
    let (frozen, _) = whole_copy(keep);
    kept(keep, FIFTH, &raised(200)).await;
    let stored = raised(200).len() as u64;
    assert!(
        frozen < Some(stored),
        "the store went on past the whole copy"
    );
    logged(keep, &raised(260)).await;
    {
        let mut log = Log::open(&keep.join("log")).expect("the log opens");
        log.kept()
            .store(stored + 1, std::sync::atomic::Ordering::Release);
        log.purge(entries(&raised(200))[stored as usize - 1].log_id)
            .await
            .expect("purged up to the store, past the whole copy, as a node does");
    }

    let fresh = |name: &str| {
        let copy = directory.path().join(name);
        copied(keep, &copy);
        copy
    };
    let (for_fourth, for_part, for_all) = (fresh("fourth"), fresh("part"), fresh("all"));

    let fourth = crate::raft::replay_applying(&for_fourth, None, FOURTH)
        .await
        .expect("a build that cannot follow says so");
    assert!(fourth.held.is_some(), "a fourth rules build is held");
    assert_eq!(fourth.at, stored, "and applies nothing past the store");

    let part = crate::raft::replay(&for_part, Some(stored + 10))
        .await
        .expect("a replay stops where it is asked to");
    assert_eq!(part.at, stored + 10);
    assert!(part.state == applied(&raised(210)));

    let all = crate::raft::replay(&for_all, None)
        .await
        .expect("a copy kept row by row replays");
    assert_eq!(all.held, None);
    assert_eq!(all.from, Some(stored), "from the store, not the whole copy");
    assert_eq!(all.at, raised(260).len() as u64);
    assert!(
        all.state == applied(&raised(260)),
        "{:?}",
        all.state.differing_tables(&applied(&raised(260)))
    );
}

/// The gate across the raise: a copy of a keep below rules 5 whose log
/// holds the raise. A build of the fourth rules is held at the raise; the
/// build that follows it, stopped at the entry before, comes to the same
/// state there: that is what the gate compares, and what follows the raise
/// only the build that follows it replays.
#[tokio::test]
async fn a_build_held_at_the_raise_and_one_that_follows_it_meet_where_the_first_is_held() {
    let directory = tempfile::tempdir().expect("a directory");
    let (old, new) = (directory.path().join("a"), directory.path().join("b"));
    kept(&old, FOURTH, &raised(0)[..2]).await;
    logged(&old, &raised(60)).await;
    copied(&old, &new);

    let held = crate::raft::replay_applying(&old, None, FOURTH)
        .await
        .expect("a build that cannot follow the raise stops at it");
    let raise_at = raised(0).len() as u64;
    assert!(held.held.is_some());
    assert_eq!(held.at, raise_at - 1, "held at the raise, the entry after");

    let there = crate::raft::replay_applying(&new, Some(held.at), FIFTH)
        .await
        .expect("the build that follows it replays to where the other was held");
    assert_eq!((there.at, there.held), (held.at, None));
    assert!(
        there.state == held.state,
        "{:?}",
        there.state.differing_tables(&held.state)
    );
}
