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
fn each_thing_a_making_leaves_is_removed_when_it_is_there_alone() {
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
    let beyond: [(&str, Vec<u8>); 6] = [
        (
            ".tmpAbC123",
            b"a temporary file where lsm-tree writes none".to_vec(),
        ),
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

#[tokio::test]
async fn a_link_at_the_place_is_followed_to_a_whole_log_and_never_removed() {
    let directory = tempfile::tempdir().expect("a directory");
    let target = directory.path().join("target");
    written(&target).await;
    let at = directory.path().join("log");
    std::os::unix::fs::symlink(&target, &at).expect("a link");
    holds_what_was_written(&at, "a link to a whole log").await;

    let unfinished_target = directory.path().join("unfinished");
    unfinished_log(&unfinished_target);
    let linked = directory.path().join("linked");
    std::os::unix::fs::symlink(&unfinished_target, &linked).expect("a link");
    let before = listed(&unfinished_target);
    let refused = Log::open(&linked)
        .err()
        .expect("a link to no whole log is refused");
    assert!(
        refused.to_string().contains("symbolic link"),
        "says so: {refused}"
    );
    assert!(fs::symlink_metadata(&linked).is_ok(), "the link is kept");
    assert_eq!(
        listed(&unfinished_target),
        before,
        "what it points to is kept byte for byte"
    );

    let dangling = directory.path().join("dangling");
    std::os::unix::fs::symlink(directory.path().join("nowhere"), &dangling).expect("a link");
    let refused = Log::open(&dangling)
        .err()
        .expect("a dangling link is refused");
    assert!(
        refused.to_string().contains("symbolic link"),
        "says so: {refused}"
    );
    assert!(
        !directory.path().join("dangling.making").exists(),
        "nothing is made beside it"
    );
}

#[test]
fn a_file_where_the_log_is_made_beside_is_refused_in_words() {
    let directory = tempfile::tempdir().expect("a directory");
    let at = directory.path().join("log");
    fs::write(beside(&at), b"a file").expect("a file");
    let refused = Log::open(&at).err().expect("refused");
    assert!(
        refused.to_string().contains("is a file"),
        "says so: {refused}"
    );
    assert_eq!(fs::read(beside(&at)).expect("kept"), b"a file");
    assert!(!at.exists(), "nothing is made");
}

#[test]
fn a_leftover_that_cannot_be_moved_aside_refuses_with_nothing_removed() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid takes nothing and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let directory = tempfile::tempdir().expect("a directory");
    let parent = directory.path().join("keep");
    let at = parent.join("log");
    fs::create_dir_all(&parent).expect("made");
    unfinished_log(&at);
    fs::write(parent.join("log.making.lock"), b"")
        .expect("the lock file, as a start before left it");
    let before = listed(&at);
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).expect("read only");
    let refused = Log::open(&at);
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).expect("writable again");
    assert!(refused.is_err(), "refused");
    assert_eq!(listed(&at), before, "the leftover is kept whole");
}

#[test]
fn a_mount_point_without_a_whole_log_is_refused_in_words() {
    let judged = super::judged(Path::new("/proc"), Path::new("/")).expect("judged");
    let super::Place::Refused(why) = judged else {
        panic!("a mount point is refused, not {judged:?}");
    };
    assert!(why.contains("mount point"), "says so: {why}");
}

#[test]
fn a_log_fjall_has_just_made_has_its_version() {
    let directory = tempfile::tempdir().expect("a directory");
    let at = directory.path().join("log");
    drop(Log::open(&at).expect("made"));
    assert_eq!(
        fs::read(at.join("version")).expect("the version"),
        b"FJL\x03",
        "fjall still writes the version the log's making is judged by"
    );
}

#[tokio::test]
async fn files_a_stop_leaves_half_written_are_taken_for_a_stopped_making() {
    let directory = tempfile::tempdir().expect("a directory");

    let temporary = directory.path().join("temporary");
    unfinished_log(&temporary);
    fs::remove_file(temporary.join("keyspaces/1/current")).expect("removed");
    fs::write(
        temporary.join("keyspaces/1/.tmpAbC123"),
        b"current, not yet renamed",
    )
    .expect("written");
    assert!(
        Log::open(&temporary).is_ok(),
        "v0 and lsm-tree's temporary current, without current: removed and made"
    );
    written(&temporary).await;
    holds_what_was_written(&temporary, "after a temporary current").await;

    let short = directory.path().join("short");
    unfinished_log(&short);
    fs::write(short.join("version"), b"FJ").expect("a short version");
    fs::write(short.join("keyspaces/1/v0"), b"").expect("an empty v0");
    fs::write(short.join("0.jnl"), b"").expect("an empty journal");
    assert!(
        Log::open(&short).is_ok(),
        "a short version at the place is not a finished making: removed and made"
    );
    written(&short).await;
    holds_what_was_written(&short, "after a short version").await;
}

#[test]
fn a_file_at_the_place_is_refused_in_words() {
    let directory = tempfile::tempdir().expect("a directory");
    let at = directory.path().join("log");
    fs::write(&at, b"a file").expect("a file");
    let refused = Log::open(&at).err().expect("refused");
    assert!(
        refused.to_string().contains("is a file"),
        "says so: {refused}"
    );
    assert_eq!(fs::read(&at).expect("kept"), b"a file");
}

#[test]
fn a_making_set_aside_and_not_yet_removed_is_removed_at_the_next_start_if_it_holds_no_more() {
    let directory = tempfile::tempdir().expect("a directory");
    let at = directory.path().join("log");
    let aside = directory.path().join("log.unfinished-1");
    unfinished_log(&aside);
    let held = directory.path().join("log.unfinished-2");
    unfinished_log(&held);
    fs::create_dir_all(held.join("keyspaces/1/tables")).expect("made");
    fs::write(held.join("keyspaces/1/tables/0"), b"a table").expect("a table");
    let before = listed(&held);
    assert!(Log::open(&at).is_ok(), "the log is made");
    assert!(!aside.exists(), "a stopped making set aside is removed");
    assert_eq!(
        listed(&held),
        before,
        "one that holds more is left where it is, byte for byte"
    );
}
