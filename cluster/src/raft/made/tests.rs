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

/// Every file under `at`, with what it holds, in order.
fn listed(at: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all = Vec::new();
    let mut left = vec![at.to_path_buf()];
    while let Some(dir) = left.pop() {
        for entry in fs::read_dir(&dir).expect("read") {
            let entry = entry.expect("an entry");
            let path = entry.path();
            if entry.file_type().expect("a type").is_dir() {
                left.push(path);
            } else {
                let held = fs::read(&path).expect("what it holds");
                all.push((path, held));
            }
        }
    }
    all.sort();
    all
}

#[tokio::test]
async fn a_log_that_lost_its_version_but_holds_writes_is_refused_and_kept_as_it_is() {
    let directory = tempfile::tempdir().expect("a directory");
    let at = directory.path().join("log");
    written(&at).await;
    let version = fs::read(at.join("version")).expect("the version");
    fs::remove_file(at.join("version")).expect("removed");
    let before = listed(&at);
    let refused = Log::open(&at).err().expect("the log is refused");
    let said = refused.to_string();
    assert!(
        said.contains(&at.display().to_string())
            && said.contains("version")
            && said.contains("nothing is removed"),
        "the refusal names the directory and what is missing: {said}"
    );
    assert_eq!(
        listed(&at),
        before,
        "nothing in the log is touched, byte for byte"
    );
    assert!(!beside(&at).exists(), "nothing is made beside it");
    fs::write(at.join("version"), version).expect("put back");
    holds_what_was_written(&at, "a log whose version is put back").await;
}

#[test]
fn a_log_whose_writes_are_only_in_tables_is_refused() {
    let directory = tempfile::tempdir().expect("a directory");
    let at = directory.path().join("log");
    let database = fjall::Database::builder(&at)
        .open()
        .expect("fjall makes a database");
    let entries = database
        .keyspace("entries", fjall::KeyspaceCreateOptions::default)
        .expect("a keyspace");
    entries
        .insert(1u64.to_be_bytes(), b"an entry")
        .expect("written");
    entries
        .rotate_memtable_and_wait()
        .expect("flushed into a table");
    drop(entries);
    drop(database);
    for (path, held) in listed(&at) {
        if path.extension().is_some_and(|extension| extension == "jnl") {
            fs::write(&path, vec![0u8; held.len()]).expect("blanked");
        }
    }
    fs::remove_file(at.join("version")).expect("removed");
    let before = listed(&at);
    let refused = Log::open(&at).err().expect("the log is refused");
    assert!(
        refused.to_string().contains("nothing is removed"),
        "refused as one that may hold writes: {refused}"
    );
    assert_eq!(
        listed(&at),
        before,
        "nothing in the log is touched, byte for byte"
    );
}

#[test]
fn a_log_another_process_is_making_is_not_made_twice() {
    let directory = tempfile::tempdir().expect("a directory");
    let at = directory.path().join("log");
    let lock = fs::File::create(at.with_file_name("log.making.lock")).expect("a lock file");
    lock.lock().expect("held, as another process would hold it");
    let refused = Log::open(&at).err().expect("refused while it is held");
    assert!(
        refused.to_string().contains("another start"),
        "says why: {refused}"
    );
    assert!(!at.exists() && !beside(&at).exists(), "nothing is made");
    drop(lock);
    assert!(Log::open(&at).is_ok(), "made once the other is done");
}

/// A log made by fjall and the log's own keyspaces, stopped before anything
/// was written and with its version gone: every file a making can leave.
fn every_member(at: &Path) -> Vec<PathBuf> {
    unfinished_log(at);
    listed(at)
        .into_iter()
        .map(|(path, _)| path.strip_prefix(at).expect("under it").to_path_buf())
        .collect()
}

fn unfinished_log(at: &Path) {
    let making = at.with_file_name("whole");
    drop(Log::open(&making).expect("a whole log"));
    fs::rename(&making, at).expect("moved");
    fs::remove_file(at.join("version")).expect("removed");
}

#[test]
fn each_thing_a_making_leaves_is_removed_alone_and_refused_once_written_in() {
    let directory = tempfile::tempdir().expect("a directory");
    let members = every_member(&directory.path().join("all"));
    assert!(
        members.iter().any(|member| member.ends_with("0.jnl"))
            && members.iter().any(|member| member.ends_with("v0"))
            && members
                .iter()
                .any(|member| member.starts_with("keyspaces/0")),
        "the members are what the module says: {members:?}"
    );
    for member in &members {
        let source = directory.path().join("all").join(member);
        let alone = directory.path().join("alone").join("log");
        let _ = fs::remove_dir_all(directory.path().join("alone"));
        fs::create_dir_all(alone.join(member).parent().expect("a parent")).expect("made");
        fs::copy(&source, alone.join(member)).expect("copied");
        assert!(
            Log::open(&alone).is_ok(),
            "{}: left alone by a stopped making, it is removed and the log made",
            member.display()
        );
    }
}

#[test]
fn anything_beyond_what_a_making_leaves_is_refused_and_kept_byte_for_byte() {
    let mut written = vec![0u8; 4096];
    written[100] = 7;
    let beyond: [(&str, Vec<u8>); 5] = [
        ("keyspaces/1/tables/0", b"a table".to_vec()),
        ("keyspaces/1/v1", b"a later version of a keyspace".to_vec()),
        ("1.jnl", vec![0u8; 4096]),
        ("0.jnl", written),
        ("something", b"anything else".to_vec()),
    ];
    for (name, held) in beyond {
        let directory = tempfile::tempdir().expect("a directory");
        let at = directory.path().join("log");
        unfinished_log(&at);
        let path = at.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("made");
        fs::write(&path, held).expect("written");
        let before = listed(&at);
        let refused = Log::open(&at)
            .err()
            .unwrap_or_else(|| panic!("{name}: refused"));
        assert!(
            refused.to_string().contains("nothing is removed"),
            "{name}: refused as one that may hold writes: {refused}"
        );
        assert_eq!(listed(&at), before, "{name}: kept byte for byte");
    }
}

#[test]
fn the_directories_above_a_log_are_made() {
    let directory = tempfile::tempdir().expect("a directory");
    let at = directory.path().join("a").join("b").join("log");
    assert!(Log::open(&at).is_ok(), "made with the directories above it");
}
