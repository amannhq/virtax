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
