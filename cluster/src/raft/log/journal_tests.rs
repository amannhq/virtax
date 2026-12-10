use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use openraft::RaftLogReader;
use openraft::entry::RaftEntry;
use openraft::storage::{IOFlushed, RaftLogStorage};
use openraft::type_config::alias::{CommittedLeaderIdOf, EntryOf, LogIdOf, VoteOf};
use openraft::vote::{RaftLeaderId, RaftVote};

use super::super::Proposal;
use super::{JOURNAL, Log, MEMTABLE, Types};

/// fjall's own bound on its journal, which the log had before [`JOURNAL`].
const FJALL_DEFAULT: u64 = 512 << 20;

/// How long fjall makes each journal file at once.
const FILE: u64 = 64 << 20;

/// The journal at its largest with the bound: the file being written, and the
/// one sealed before it until the partitions holding it are flushed. fjall
/// seals a file at the first flush after it is full, so a sealed file may run
/// past [`FILE`] by what came between.
const MOST: u64 = 2 * FILE + 2 * MEMTABLE;

/// Bytes that do not compress, so that what reaches the journal is as large
/// as what is written.
fn noise(seed: u64, bytes: usize) -> Vec<u8> {
    let mut state = seed | 1;
    (0..bytes)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect()
}

fn id(term: u64, index: u64) -> LogIdOf<Types> {
    LogIdOf::<Types>::new(CommittedLeaderIdOf::<Types>::new(term, 1), index)
}

fn entry(term: u64, index: u64, bytes: usize) -> EntryOf<Types> {
    EntryOf::<Types>::new_normal(
        id(term, index),
        Proposal {
            from: String::from("worker-1"),
            change: noise(index, bytes),
            trace: None,
        },
    )
}

/// Appends `count` entries carrying changes of `bytes` each as a leader does
/// under the rules the cluster runs, each followed by the commit mark and
/// every 64th by a new term's vote, and answers the largest journal seen and
/// how long each write took.
async fn written(log: &mut Log, count: u64, bytes: usize) -> (u64, Vec<Duration>) {
    log.rules()
        .store(super::super::entry::COMPACT_RULES, Ordering::Release);
    let mut most = 0;
    let mut taken = Vec::with_capacity(count as usize * 2);
    let mut term = 1;
    for index in 1..=count {
        if index % 64 == 0 {
            term += 1;
            let started = Instant::now();
            log.save_vote(&VoteOf::<Types>::from_leader_id(
                CommittedLeaderIdOf::<Types>::new(term, 1),
                true,
            ))
            .await
            .expect("the vote is written");
            taken.push(started.elapsed());
        }
        let started = Instant::now();
        log.append([entry(term, index, bytes)], IOFlushed::noop())
            .await
            .expect("an entry is appended");
        taken.push(started.elapsed());
        let started = Instant::now();
        log.save_committed(Some(id(term, index)))
            .await
            .expect("the commit mark is written");
        taken.push(started.elapsed());
        if index % 16 == 0 {
            most = most.max(journal(log).await);
        }
    }
    (most.max(journal(log).await), taken)
}

async fn journal(log: &Log) -> u64 {
    log.current()
        .await
        .database
        .journal_disk_space()
        .expect("the journal's size")
}

#[tokio::test]
async fn the_journal_stays_bounded_while_entries_votes_and_commit_marks_are_written() {
    const BYTES: usize = 256 << 10;
    const COUNT: u64 = 1_800;
    let directory = tempfile::tempdir().expect("a directory");
    let at = directory.path().join("log");
    let mut log = Log::open(&at).expect("the log opens");
    let (most, _) = written(&mut log, COUNT, BYTES).await;
    let all = log
        .current()
        .await
        .database
        .disk_space()
        .expect("the log's size");
    assert!(
        most <= MOST,
        "{} MiB of log left {} MiB of journal at most, past {} MiB",
        all >> 20,
        most >> 20,
        MOST >> 20
    );
    drop(log);
    let started = Instant::now();
    let mut log = Log::open(&at).expect("the log opens again");
    let opened = started.elapsed();
    let left = journal(&log).await;
    assert!(left <= MOST, "an open finds {} MiB of journal", left >> 20);
    let last = log.try_get_log_entries(COUNT..=COUNT).await.expect("read");
    assert_eq!(last, vec![entry(COUNT / 64 + 1, COUNT, BYTES)]);
    assert_eq!(
        log.read_committed().await.expect("read"),
        Some(id(COUNT / 64 + 1, COUNT))
    );
    assert_eq!(
        log.read_vote().await.expect("read"),
        Some(VoteOf::<Types>::from_leader_id(
            CommittedLeaderIdOf::<Types>::new(COUNT / 64 + 1, 1),
            true,
        ))
    );
    println!(
        "virtax-try: a log of {} MiB; the journal at most {} MiB, {} MiB at the open again, which took {opened:?}",
        all >> 20,
        most >> 20,
        left >> 20
    );
}

fn percentile(mut taken: Vec<Duration>, at: f64) -> Duration {
    taken.sort();
    let index = ((taken.len() as f64 - 1.0) * at).round() as usize;
    taken.get(index).copied().unwrap_or_default()
}

/// What the bound costs a write, against fjall's own: run in release, with a
/// TMPDIR on a disk where a sync waits for the disk.
///
/// TMPDIR=DIR cargo test --release -p virtax-cluster --lib journal_tests::commit -- --ignored --nocapture
#[tokio::test]
#[ignore = "a measurement, run in release"]
async fn commit_latency_with_the_bound_and_without() {
    const BYTES: usize = 8 << 10;
    const COUNT: u64 = 50_000;
    let bounds = [("fjall's 512 MiB", FJALL_DEFAULT), ("64 MiB", JOURNAL)];
    for (name, bound) in bounds.into_iter().chain(bounds.into_iter().rev()) {
        let directory = tempfile::tempdir().expect("a directory");
        let at = directory.path().join("log");
        let mut log = Log::open_with(&at, bound).expect("the log opens");
        let (most, taken) = written(&mut log, COUNT, BYTES).await;
        drop(log);
        let started = Instant::now();
        let log = Log::open_with(&at, bound).expect("the log opens again");
        let opened = started.elapsed();
        let left = journal(&log).await;
        println!(
            "virtax-try: journal bound {name}: {COUNT} entries of a {BYTES}-byte change; a write's median {:?}, p99 {:?}, p99.9 {:?}, max {:?}; the journal at most {} MiB, {} MiB at the open again, which took {opened:?}",
            percentile(taken.clone(), 0.5),
            percentile(taken.clone(), 0.99),
            percentile(taken.clone(), 0.999),
            percentile(taken, 1.0),
            most >> 20,
            left >> 20
        );
    }
}
