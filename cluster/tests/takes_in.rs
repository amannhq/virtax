//! This build takes in the keeps a released build's node wrote, the way a
//! node does at start, through the takes_in tool. The keeps in
//! cluster/tests/takes-in/*.tar.gz are written by the build named in
//! written-by (cluster/tests/takes-in/make), from the runs of same_state
//! seeds, with part of each run applied and kept and the rest only in its
//! log, each beside the state that build's node came to at the log's end:
//! one plain, one cut where every kind held as a table has rows, one with a
//! snapshot set aside at rules 6 (which no build applies), one with a
//! snapshot set aside at rules 5 (which the released build does not apply
//! and this one does), and a worker's. The keeps are written with a pinned
//! harness, so what they are held to is read from them and from the state
//! the released build's node came to, never from today's generator.
//! The tool fails closed: every keep it cannot judge whole fails it, with
//! words of its own and none of the passing line's words, and it never
//! writes into the copy it was given nor says a string read from it.

#![allow(deprecated, reason = "the harness's modules build agreed states whole")]
#![allow(dead_code, reason = "the harness's modules, of which this uses a part")]

#[path = "same_state/adapter.rs"]
mod adapter;
#[path = "same_state/canonical.rs"]
mod canonical;
#[path = "same_state/generator.rs"]
mod generator;
#[path = "../examples/takes_in.rs"]
mod takes_in;

use std::path::{Path, PathBuf};

use takes_in::{FromBase, Starts, Which};
use virtax_cluster::proto;
use virtax_machine::proto as model;

/// The words only a passing run says.
const PASSING: [&str; 4] = ["the same", "came up", "unchanged", "PASSED"];

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/takes-in")
}

/// SEED, RULES, APPLIED and the changes in the log of the fixture `name`,
/// as it was written.
fn written(name: &str) -> (u64, u32, usize, usize) {
    let lines = std::fs::read_to_string(fixture().join("written-by")).expect("written-by");
    let words: Vec<&str> = lines
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .find(|words| words.first() == Some(&name))
        .unwrap_or_else(|| panic!("{name} in written-by"));
    (
        words[3].parse().expect("seed"),
        words[5].parse().expect("rules"),
        words[7].parse().expect("applied"),
        words[11].parse().expect("changes"),
    )
}

/// The fixture `name` unpacked into `into`: its keep, and the base build's
/// state at the log's end where it has one.
fn unpacked(name: &str, into: &Path) -> (PathBuf, Option<PathBuf>) {
    let status = std::process::Command::new("tar")
        .arg("-C")
        .arg(into)
        .arg("-xzf")
        .arg(fixture().join(format!("{name}.tar.gz")))
        .status()
        .expect("tar");
    assert!(status.success(), "the keep unpacks");
    let end = into.join("end.state");
    (into.join("keep"), end.exists().then_some(end))
}

/// The rows of every kind of the state the released build's node came to at
/// the log's end, as this build takes it in.
fn end_rows(end: &Path) -> std::collections::BTreeMap<&'static str, usize> {
    let bytes = std::fs::read(end).expect("the end state");
    let state = virtax_cluster::state::State::decode(&bytes).expect("the end state reads");
    takes_in::rows(&state.encode())
}

fn number_of(field: &str) -> u32 {
    proto::STATE_FIELDS
        .iter()
        .find(|(name, _)| *name == field)
        .map(|(_, number)| *number)
        .unwrap_or_else(|| panic!("{field}"))
}

/// The records of a whole state, each with its field number.
fn records(whole: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut left = whole;
    let mut found = Vec::new();
    while !left.is_empty() {
        let start = whole.len() - left.len();
        let (number, wire) = prost::encoding::decode_key(&mut left).expect("a key");
        prost::encoding::skip_field(wire, number, &mut left, Default::default()).expect("a field");
        found.push((number, whole[start..whole.len() - left.len()].to_vec()));
    }
    found
}

fn rewritten(keep: &Path, table: &str, column: &str, change: impl FnOnce(Vec<u8>) -> Vec<u8>) {
    let connection = rusqlite::Connection::open(keep.join("state.sqlite")).expect("opens");
    let whole: Vec<u8> = connection
        .query_row(&format!("SELECT {column} FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("a state");
    connection
        .execute(
            &format!("UPDATE {table} SET {column} = ?1"),
            [&change(whole)],
        )
        .expect("written");
}

/// The first member listed in the kept state, written twice at the end of
/// the state in `column` of `table`: two rows of one key.
fn planted(keep: &Path, table: &str, column: &str) {
    let connection = rusqlite::Connection::open(keep.join("state.sqlite")).expect("opens");
    let kept: Vec<u8> = connection
        .query_row("SELECT state FROM kept", [], |row| row.get(0))
        .expect("a kept state");
    drop(connection);
    let members = number_of("members");
    let member = records(&kept)
        .into_iter()
        .find(|(number, _)| *number == members)
        .map(|(_, bytes)| bytes)
        .expect("the kept state has a member");
    rewritten(keep, table, column, |mut whole| {
        whole.extend_from_slice(&member);
        whole.extend_from_slice(&member);
        whole
    });
}

/// The first two rows of `field` in the kept state swapped: the same rows,
/// the same counts, another order.
fn swapped(keep: &Path, field: &str) {
    let number = number_of(field);
    rewritten(keep, "kept", "state", |whole| {
        let mut all = records(&whole);
        let at: Vec<usize> = all
            .iter()
            .enumerate()
            .filter(|(_, (n, _))| *n == number)
            .map(|(at, _)| at)
            .take(2)
            .collect();
        assert_eq!(at.len(), 2, "two rows of {field}");
        all.swap(at[0], at[1]);
        all.into_iter().flat_map(|(_, bytes)| bytes).collect()
    });
}

fn sql(keep: &Path, statement: &str) {
    rusqlite::Connection::open(keep.join("state.sqlite"))
        .expect("opens")
        .execute(statement, [])
        .expect("done");
}

async fn taken(keep: &Path, scratch: &Path, end: Option<&Path>) -> takes_in::Report {
    takes_in::take_in(keep, scratch, end).await.expect("read")
}

/// The run of the command line on `keep`: its exit code and its last line.
async fn ran(keep: &Path, scratch: &Path, end: Option<&Path>) -> (i32, String) {
    let mut args = Vec::new();
    if let Some(end) = end {
        args.extend([String::from("--end"), end.display().to_string()]);
    }
    args.extend([keep.display().to_string(), scratch.display().to_string()]);
    takes_in::run(&args).await
}

/// A failing run: none of the passing words in any line, the copy as it
/// was, and the last line FAILED with `why`.
async fn fails(keep: &Path, scratch: &Path, why: &str) -> takes_in::Report {
    let before = takes_in::hashes(keep).expect("hashed");
    let report = taken(keep, scratch, None).await;
    assert!(report.failed(), "{:#?}", report.lines);
    assert_eq!(
        report.failures.first().map(String::as_str),
        Some(why),
        "{:#?}",
        report.lines
    );
    for line in &report.lines {
        for word in PASSING {
            assert!(!line.contains(word), "a failing run says {word:?}: {line}");
        }
    }
    assert_eq!(takes_in::hashes(keep).expect("hashed"), before);
    let (code, last) = ran(keep, &scratch.with_extension("ran"), None).await;
    assert_eq!((code, last), (1, format!("takes_in: FAILED: {why}")));
    report
}

#[tokio::test(flavor = "multi_thread")]
async fn the_keeps_of_the_released_build_are_taken_in_over_every_entry_of_their_logs() {
    for (name, done, refused) in [
        ("keep", 698, 502),
        ("keep-wide", 1851, 1299),
        ("keep-worker", 1771, 1279),
    ] {
        let (_, _, applied, changes) = written(name);
        let directory = tempfile::tempdir().expect("a directory");
        let (keep, end) = unpacked(name, directory.path());
        let end = end.expect("an end state");
        let report = taken(&keep, &directory.path().join("scratch"), Some(&end)).await;
        assert!(!report.failed(), "{name}: {:#?}", report.lines);
        assert_eq!(report.from_base, Some(FromBase::Same), "{name}");
        assert_eq!(report.to_end, Some(FromBase::Same), "{name}");
        assert_eq!(report.against_end, Some(FromBase::Same), "{name}");
        assert_eq!(
            (report.done, report.refused_changes),
            (done, refused),
            "{name}"
        );
        assert_eq!(
            report.started,
            Some(end_rows(&end)),
            "{name}: {:#?}",
            report.lines
        );
        assert_eq!(report.replayed as usize, changes - applied, "{name}");
        assert_eq!(
            (report.control, report.learner),
            (Some(Starts::Opens), Some(Starts::Opens))
        );
        assert!(report.unchanged, "{name}");
        let (code, last) = ran(&keep, &directory.path().join("ran"), Some(&end)).await;
        assert_eq!(code, 0, "{name}: {last}");
        assert!(last.starts_with("takes_in: PASSED: "), "{name}: {last}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_wide_keep_holds_rows_of_every_kind_held_as_a_table_that_the_released_build_writes() {
    let directory = tempfile::tempdir().expect("a directory");
    let (keep, end) = unpacked("keep-wide", directory.path());
    let report = taken(&keep, &directory.path().join("scratch"), None).await;
    let kept = &report.rows_of[&Which::Kept];
    let written = end_rows(&end.expect("an end state"));
    let empty: Vec<&&str> = proto::HELD_FIELDS
        .iter()
        .filter(|kind| written[**kind] > 0 && kept[**kind] == 0)
        .collect();
    assert!(
        empty.is_empty(),
        "kinds held as tables with no row kept: {empty:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_rows_of_one_member_planted_in_the_kept_state_are_refused_and_no_node_runs() {
    let directory = tempfile::tempdir().expect("a directory");
    let (keep, _) = unpacked("keep", directory.path());
    planted(&keep, "kept", "state");
    let words = "the kept state cannot be read: the state lists rows no table holds: members: two rows of key <a key of 4 bytes>: the kind's key is not what tells its things apart; it is not opened, and a person must look at it";
    let report = fails(
        &keep,
        &directory.path().join("scratch"),
        &format!("the kept state: {words}"),
    )
    .await;
    assert_eq!(report.refused, [words]);
    assert_eq!(
        (report.control, report.learner),
        (Some(Starts::Refuses), Some(Starts::Refuses))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn on_a_snapshot_set_aside_a_real_control_node_refuses_and_a_real_worker_runs_held_up() {
    let directory = tempfile::tempdir().expect("a directory");
    let (keep, _) = unpacked("keep-aside", directory.path());
    let held = "the cluster applies changes by rules 6, and this node's build applies rules 1 to 5: it applies nothing more until it is given a build that can";
    let report = fails(
        &keep,
        &directory.path().join("scratch"),
        &format!("the start is held up: {held}"),
    )
    .await;
    assert!(
        report.rows_of.contains_key(&Which::Aside),
        "{:#?}",
        report.lines
    );
    assert_eq!(report.held_up.as_deref(), Some(held));
    assert_eq!(
        (report.control, report.learner),
        (Some(Starts::Refuses), Some(Starts::OpensHeld))
    );
    assert!(report.lines.contains(&format!(
        "by node kind, a real start of each: control: REFUSES: {held}; worker or ingress: RUNS HELD UP"
    )));
}

/// The released build sets aside a snapshot at rules 5, which it does not
/// apply; this build applies rules 5, so its node installs it at start and
/// replays the log after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_snapshot_the_released_build_set_aside_at_rules_this_build_applies_is_installed_and_taken_in()
 {
    let (_, _, applied, changes) = written("keep-aside-5");
    let directory = tempfile::tempdir().expect("a directory");
    let (keep, _) = unpacked("keep-aside-5", directory.path());
    let report = taken(&keep, &directory.path().join("scratch"), None).await;
    assert!(!report.failed(), "{:#?}", report.lines);
    assert!(
        report.rows_of.contains_key(&Which::Aside),
        "{:#?}",
        report.lines
    );
    assert_eq!(report.to_end, Some(FromBase::Same), "{:#?}", report.lines);
    assert_eq!(report.replayed as usize, changes - applied);
    assert_eq!(
        (report.control, report.learner),
        (Some(Starts::Opens), Some(Starts::Opens))
    );
    let (code, last) = ran(&keep, &directory.path().join("ran"), None).await;
    assert_eq!(code, 0, "{last}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_snapshot_set_aside_with_two_rows_of_one_key_is_said_with_the_keys_length() {
    let directory = tempfile::tempdir().expect("a directory");
    let (keep, _) = unpacked("keep-aside", directory.path());
    planted(&keep, "set_aside", "snapshot");
    let held = "the snapshot: the state lists rows no table holds: members: two rows of key <a key of 4 bytes>: the kind's key is not what tells its things apart";
    let report = fails(
        &keep,
        &directory.path().join("scratch"),
        &format!("the start is held up: {held}"),
    )
    .await;
    assert_eq!(report.held_up.as_deref(), Some(held), "{:#?}", report.lines);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_state_that_differs_from_the_replay_fails_with_the_same_rows_in_another_order() {
    for field in ["making", "machines"] {
        let directory = tempfile::tempdir().expect("a directory");
        let (keep, _) = unpacked("keep", directory.path());
        swapped(&keep, field);
        let report = fails(
            &keep,
            &directory.path().join("scratch"),
            "this build replaying from the replay base at 1 does not come to the state the node kept at 1201",
        )
        .await;
        assert_eq!(report.from_base, Some(FromBase::Differs), "{field}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_state_at_the_logs_end_that_differs_fails() {
    let directory = tempfile::tempdir().expect("a directory");
    let (keep, end) = unpacked("keep-worker", directory.path());
    let end = end.expect("an end state");
    let mut all = records(&std::fs::read(&end).expect("read"));
    let making = number_of("making");
    let at: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, (n, _))| *n == making)
        .map(|(at, _)| at)
        .take(2)
        .collect();
    all.swap(at[0], at[1]);
    std::fs::write(
        &end,
        all.into_iter().flat_map(|(_, b)| b).collect::<Vec<_>>(),
    )
    .expect("written");
    let report = taken(&keep, &directory.path().join("scratch"), Some(&end)).await;
    assert_eq!(report.against_end, Some(FromBase::Differs));
    assert_eq!(
        report.failures,
        ["this build does not come to the state the base build came to at the log's end"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keep_the_tool_cannot_judge_whole_fails_each_in_its_own_words() {
    type Damage = fn(&Path);
    let cases: [(&str, Damage, &str); 6] = [
        (
            "no log",
            |keep| std::fs::remove_dir_all(keep.join("log")).expect("removed"),
            "the keep has no log/",
        ),
        (
            "no kept row",
            |keep| sql(keep, "DELETE FROM kept"),
            "the keep has no kept state: no row in kept",
        ),
        (
            "no replay base",
            |keep| sql(keep, "DELETE FROM replay_base"),
            "the keep has no replay base: no row in replay_base",
        ),
        (
            "kept past the log's end",
            |keep| {
                sql(
                    keep,
                    "UPDATE kept SET applied = json_set(applied, '$.index', 9999)",
                )
            },
            "the kept state at 9999 is past the log's end (last Some(3569), committed 3569)",
        ),
        (
            "a base the log was purged past",
            |keep| {
                sql(
                    keep,
                    "UPDATE replay_base SET applied = json_set(applied, '$.index', 0)",
                )
            },
            "the log is purged to Some(1), past the replay base at 0: the replay from the base cannot be done",
        ),
        (
            "a journal cut mid-entry",
            |keep| {
                let journal = std::fs::OpenOptions::new()
                    .write(true)
                    .open(keep.join("log/0.jnl"))
                    .expect("the journal");
                journal.set_len(150_000).expect("cut");
            },
            "the log holds no entry and nothing committed: its journal opens empty",
        ),
    ];
    for (what, damage, why) in cases {
        let directory = tempfile::tempdir().expect("a directory");
        let (keep, _) = unpacked("keep", directory.path());
        damage(&keep);
        let report = taken(&keep, &directory.path().join("scratch"), None).await;
        assert_eq!(
            report.failures.first().map(String::as_str),
            Some(why),
            "{what}: {:#?}",
            report.lines
        );
        fails(&keep, &directory.path().join("again"), why).await;
    }
}

/// A state.sqlite older than its log: a node of this build writes, keeps
/// and purges its log as raft does; the state.sqlite of an early copy is put
/// in a later copy whose log the node has purged past that state.
#[tokio::test(flavor = "multi_thread")]
async fn a_log_purged_past_the_kept_state_by_the_nodes_own_log_fails() {
    use openraft::storage::RaftLogStorage;
    let directory = tempfile::tempdir().expect("a directory");
    let live = directory.path().join("live");
    let (stop, writing) = writing(&live);
    let early = directory.path().join("early");
    while takes_in::copy_live(&live, &early).is_err() {}
    let kept: u64 = rusqlite::Connection::open(early.join("state.sqlite"))
        .expect("opens")
        .query_row(
            "SELECT json_extract(applied, '$.index') FROM kept",
            [],
            |row| row.get(0),
        )
        .expect("a kept state");
    let late = directory.path().join("late");
    let mut purged = 0;
    for _ in 0..300 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if late.exists() {
            std::fs::remove_dir_all(&late).expect("removed");
        }
        if takes_in::copy_live(&live, &late).is_err() {
            continue;
        }
        let mut log = virtax_cluster::raft::Log::open(&late.join("log")).expect("the log");
        purged = log
            .get_log_state()
            .await
            .expect("a state")
            .last_purged_log_id
            .map_or(0, |id| id.index);
        if purged > kept {
            break;
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Release);
    writing.join().expect("the writer");
    assert!(
        purged > kept,
        "the log was purged to {purged} only, the early state kept at {kept}"
    );
    std::fs::copy(early.join("state.sqlite"), late.join("state.sqlite")).expect("put");
    fails(
        &late,
        &directory.path().join("scratch"),
        &format!("the log is purged to Some({purged}), past the kept state at {kept}: entries after it are gone"),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scratch_that_is_holds_or_lies_inside_the_copy_is_refused_before_anything_is_written() {
    let directory = tempfile::tempdir().expect("a directory");
    let (keep, _) = unpacked("keep", directory.path());
    let before = takes_in::hashes(&keep).expect("hashed");
    for scratch in [
        keep.clone(),
        directory.path().to_owned(),
        keep.join("scratch"),
        keep.join("log/scratch"),
    ] {
        let error = takes_in::take_in(&keep, &scratch, None)
            .await
            .expect_err("refused");
        assert!(
            error
                .to_string()
                .starts_with("SCRATCH is COPY, holds it or lies inside it")
                || error
                    .to_string()
                    .starts_with("SCRATCH exists and is not an empty directory"),
            "{}: {error}",
            scratch.display()
        );
        assert_eq!(takes_in::hashes(&keep).expect("hashed"), before);
        assert!(!keep.join("scratch").exists());
    }
    let full = directory.path().join("full");
    std::fs::create_dir_all(full.join("other")).expect("made");
    let error = takes_in::take_in(&keep, &full, None)
        .await
        .expect_err("refused");
    assert!(
        error
            .to_string()
            .starts_with("SCRATCH exists and is not an empty directory")
    );
    assert!(full.join("other").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_only_copy_is_taken_in_and_only_what_the_run_made_is_removed() {
    use std::os::unix::fs::PermissionsExt;
    fn mode(under: &Path, writable: bool) {
        for entry in std::fs::read_dir(under).expect("read") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                mode(&path, writable);
            }
            let bits = if path.is_dir() { 0o755 } else { 0o644 };
            let bits = if writable { bits } else { bits & 0o555 };
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(bits)).expect("set");
        }
    }
    let directory = tempfile::tempdir().expect("a directory");
    let (keep, end) = unpacked("keep-worker", directory.path());
    mode(&keep, false);
    let before = takes_in::hashes(&keep).expect("hashed");
    let empty = directory.path().join("empty");
    std::fs::create_dir(&empty).expect("made");
    let report = taken(&keep, &empty, end.as_deref()).await;
    assert!(!report.failed(), "{:#?}", report.lines);
    assert_eq!(takes_in::hashes(&keep).expect("hashed"), before);
    assert!(empty.exists() && std::fs::read_dir(&empty).expect("read").next().is_none());
    let made = directory.path().join("made");
    assert!(!taken(&keep, &made, end.as_deref()).await.failed());
    assert!(!made.exists());
    mode(&keep, true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_row_is_said_by_its_field_and_never_by_what_it_holds() {
    for (column, marker, why) in [
        (
            "applied",
            "MKAPPLIEDllll",
            "kept.applied, a log id, is not what a node writes there",
        ),
        (
            "membership",
            "MKNODEkkkk",
            "kept.membership, a stored membership, is not what a node writes there",
        ),
    ] {
        let directory = tempfile::tempdir().expect("a directory");
        let (keep, _) = unpacked("keep", directory.path());
        sql(
            &keep,
            &format!(
                "UPDATE kept SET {column} = json_set({column}, '$.log_id', '{marker}', '$.leader_id', '{marker}')"
            ),
        );
        let report = taken(&keep, &directory.path().join("scratch"), None).await;
        assert_eq!(
            report.failures.first().map(String::as_str),
            Some(why),
            "{:#?}",
            report.lines
        );
        let (_, last) = ran(&keep, &directory.path().join("ran"), None).await;
        for line in report.lines.iter().chain([&last]) {
            assert!(!line.contains(&marker[..6]), "{line}");
        }
    }
}

/// A node that keeps writing: its own `Log` and `Machine`, given the changes
/// of a seed's run in batches, keeping as a node keeps and purging its log
/// every 2,000 entries, as raft asks after a snapshot (the log holds the
/// purge back to the replay base), until
/// told to stop.
fn writer(
    at: PathBuf,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::thread::JoinHandle<u64> {
    use openraft::entry::RaftEntry;
    use openraft::storage::{IOFlushed, RaftLogStorage, RaftStateMachine};
    use openraft::type_config::alias::{CommittedLeaderIdOf, EntryOf, LogIdOf, SnapshotMetaOf};
    use openraft::vote::RaftLeaderId;
    use virtax_cluster::raft::{Log, Machine, Proposal, Types};
    let id = |index: u64| LogIdOf::<Types>::new(CommittedLeaderIdOf::<Types>::new(1, 7), index);
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime")
            .block_on(async move {
                let mut log = Log::open(&at.join("log")).expect("the log");
                let mut machine = Machine::open(&at.join("state.sqlite"), &mut log)
                    .await
                    .expect("the state");
                let voters: std::collections::BTreeSet<u64> = ["ctl-0", "ctl-1", "ctl-2"]
                    .into_iter()
                    .map(|name| {
                        virtax_cluster::raft::id(&virtax_cluster::NodeName::from(name.to_owned()))
                    })
                    .collect();
                let nodes: std::collections::BTreeMap<u64, openraft::BasicNode> = voters
                    .iter()
                    .map(|id| (*id, openraft::BasicNode::new("ctl:7000")))
                    .collect();
                let meta = SnapshotMetaOf::<Types> {
                    last_log_id: Some(id(1)),
                    last_membership: openraft::StoredMembership::new(
                        Some(id(1)),
                        openraft::Membership::new(vec![voters], nodes).expect("a membership"),
                    ),
                };
                machine
                    .install_snapshot(&meta, generator::start(4, 7).into())
                    .await
                    .expect("installed");
                log.purge(id(1)).await.expect("purged");
                let mut index = 1;
                for batch in generator::generated(7, 1_500, 4).chunks(20).cycle() {
                    if stop.load(std::sync::atomic::Ordering::Acquire) {
                        break;
                    }
                    let entries: Vec<_> = batch
                        .iter()
                        .map(|change| {
                            index += 1;
                            EntryOf::<Types>::new_normal(
                                id(index),
                                Proposal {
                                    from: String::from("ctl-0"),
                                    change: prost::Message::encode_to_vec(change),
                                    trace: None,
                                },
                            )
                        })
                        .collect();
                    let last = entries.last().map(|entry| entry.log_id);
                    log.append(entries.clone(), IOFlushed::noop())
                        .await
                        .expect("appended");
                    log.save_committed(last).await.expect("committed");
                    machine
                        .apply(tokio_stream::iter(
                            entries.into_iter().map(|entry| Ok((entry, None))),
                        ))
                        .await
                        .expect("applied");
                    if let Some(last) = last.filter(|last| last.index % 2_000 < 20) {
                        log.purge(last).await.expect("purged");
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                index
            })
    })
}

fn writing(
    live: &Path,
) -> (
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::thread::JoinHandle<u64>,
) {
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writing = writer(live.to_owned(), stop.clone());
    while !live.join("state.sqlite").exists() || !live.join("log").exists() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_millis(1_500));
    (stop, writing)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_changes_while_it_is_taken_in_fails() {
    let directory = tempfile::tempdir().expect("a directory");
    let live = directory.path().join("live");
    let (stop, writing) = writing(&live);
    let report = taken(&live, &directory.path().join("scratch"), None).await;
    stop.store(true, std::sync::atomic::Ordering::Release);
    writing.join().expect("the writer");
    assert!(!report.unchanged, "{:#?}", report.lines);
    assert!(
        report
            .failures
            .iter()
            .any(|why| why.starts_with("THE COPY CHANGED")),
        "{:#?}",
        report.failures
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "eight minutes: the end gate runs it with --include-ignored"]
async fn a_copy_taken_while_a_node_writes_and_keeps_is_taken_in_twenty_times() {
    let directory = tempfile::tempdir().expect("a directory");
    let live = directory.path().join("live");
    let (stop, writing) = writing(&live);
    let mut opened = Vec::new();
    let mut retaken = 0;
    for round in 0..20 {
        let copy = directory.path().join(format!("copy-{round}"));
        let mut taken_again = 0;
        while let Err(error) = takes_in::copy_live(&live, &copy) {
            taken_again += 1;
            assert!(taken_again < 50, "round {round}: {error}");
        }
        retaken += taken_again;
        let report = taken(
            &copy,
            &directory.path().join(format!("scratch-{round}")),
            None,
        )
        .await;
        assert!(!report.failed(), "round {round}: {:#?}", report.lines);
        assert_eq!(report.from_base, Some(FromBase::Same), "round {round}");
        assert_eq!(report.to_end, Some(FromBase::Same), "round {round}");
        opened.push(report.replayed);
        std::fs::remove_dir_all(&copy).expect("removed");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    stop.store(true, std::sync::atomic::Ordering::Release);
    let written = writing.join().expect("the writer");
    println!(
        "the writer came to {written}; copies taken again as the run sheet says: {retaken}; entries each copy's start read: {opened:?}"
    );
    let _ = (std::any::type_name::<model::Size>(), canonical::descriptors);
}
