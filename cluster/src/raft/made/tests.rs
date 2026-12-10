use std::fs;
use std::path::{Path, PathBuf};

use openraft::RaftLogReader;
use openraft::entry::RaftEntry;
use openraft::storage::{IOFlushed, RaftLogStorage};
use openraft::type_config::alias::{CommittedLeaderIdOf, EntryOf, LogIdOf, VoteOf};
use openraft::vote::{RaftLeaderId, RaftVote};

use super::super::{Log, Types};

fn id(index: u64) -> LogIdOf<Types> {
    LogIdOf::<Types>::new(CommittedLeaderIdOf::<Types>::new(3, 1), index)
}

fn vote() -> VoteOf<Types> {
    VoteOf::<Types>::from_leader_id(CommittedLeaderIdOf::<Types>::new(3, 1), true)
}

fn beside(at: &Path) -> PathBuf {
    at.with_file_name("log.making")
}

/// A database fjall was stopped in the middle of making: everything but the
/// version it writes last.
fn unfinished(at: &Path) {
    let database = fjall::Database::builder(at)
        .open()
        .expect("fjall makes a database");
    database
        .keyspace("entries", fjall::KeyspaceCreateOptions::default)
        .expect("a keyspace");
    drop(database);
    fs::remove_file(at.join("version")).expect("the version is there");
}

/// A whole log, with what it was given written in it.
async fn written(at: &Path) {
    let mut log = Log::open(at).expect("the log opens");
    log.append(
        (1..=3).map(|index| EntryOf::<Types>::new_blank(id(index))),
        IOFlushed::noop(),
    )
    .await
    .expect("appended");
    log.save_vote(&vote()).await.expect("voted");
}

async fn holds_what_was_written(at: &Path, case: &str) {
    let mut log = Log::open(at)
        .unwrap_or_else(|error| panic!("{case}: the log does not open again: {error}"));
    let held: Vec<u64> = log
        .try_get_log_entries(0..)
        .await
        .expect("read")
        .into_iter()
        .map(|entry| entry.log_id.index)
        .collect();
    assert_eq!(held, [1, 2, 3], "{case}: the entries");
    assert_eq!(
        log.read_vote().await.expect("read"),
        Some(vote()),
        "{case}: the vote"
    );
}

/// What a stop left on disk, made at the log's place.
type Left = fn(&Path);

#[tokio::test]
async fn a_log_stopped_at_any_step_of_its_making_opens_and_keeps_what_it_is_then_given() {
    let cases: [(&str, Left); 7] = [
        ("nothing at its place", |_| {}),
        ("an empty directory at its place", |at| {
            fs::create_dir_all(at).expect("made")
        }),
        ("fjall's lock and keyspaces only", |at| {
            fs::create_dir_all(at.join("keyspaces")).expect("made");
            fs::write(at.join("lock"), b"").expect("made");
        }),
        (
            "a database fjall had not written its version for",
            unfinished,
        ),
        ("a whole log beside its place, before the rename", |at| {
            let making = beside(at);
            drop(Log::open(&making).expect("a log beside"));
        }),
        ("a half-made log beside its place", |at| {
            unfinished(&beside(at))
        }),
        ("half-made at its place and beside it", |at| {
            unfinished(at);
            unfinished(&beside(at));
        }),
    ];
    for (case, made) in cases {
        let directory = tempfile::tempdir().expect("a directory");
        let at = directory.path().join("keep").join("log");
        fs::create_dir_all(at.parent().expect("a parent")).expect("made");
        made(&at);
        let opened = Log::open(&at);
        assert!(
            opened.is_ok(),
            "{case}: the log does not open: {:?}",
            opened.err()
        );
        drop(opened);
        assert!(
            !beside(&at).exists(),
            "{case}: the directory beside is left"
        );
        written(&at).await;
        holds_what_was_written(&at, case).await;
    }
}

#[tokio::test]
async fn a_whole_log_is_never_made_again() {
    let directory = tempfile::tempdir().expect("a directory");
    let at = directory.path().join("log");
    written(&at).await;
    unfinished(&beside(&at));
    holds_what_was_written(&at, "a whole log with a half-made one beside it").await;
}
