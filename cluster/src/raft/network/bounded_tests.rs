use openraft::entry::RaftEntry;
use openraft::type_config::alias::{CommittedLeaderIdOf, EntryOf, LogIdOf, VoteOf};
use openraft::vote::{RaftLeaderId, RaftVote};

use super::*;
use crate::raft::Proposal;

fn entry(index: u64, bytes: usize) -> EntryOf<Types> {
    EntryOf::<Types>::new_normal(
        LogIdOf::<Types>::new(CommittedLeaderIdOf::<Types>::new(1, 7), index),
        Proposal {
            from: String::from("ctl-0"),
            change: vec![7; bytes],
            trace: None,
        },
    )
}

fn request(sizes: &[usize]) -> AppendEntriesRequest<Types> {
    AppendEntriesRequest {
        vote: VoteOf::<Types>::from_leader_id(CommittedLeaderIdOf::<Types>::new(1, 7), true),
        prev_log_id: None,
        leader_commit: None,
        entries: (1..)
            .zip(sizes)
            .map(|(index, bytes)| entry(index, *bytes))
            .collect(),
    }
}

fn sent(sizes: &[usize], most: usize) -> Vec<u64> {
    bounded(request(sizes), most, false)
        .entries
        .iter()
        .map(|entry| entry.log_id.index)
        .collect()
}

#[test]
fn small_entries_travel_together_up_to_the_bound() {
    let one = size(&entry(1, 100));
    assert_eq!(
        sent(&[100; 10], one * 10 + 10),
        (1..=10).collect::<Vec<_>>()
    );
    assert_eq!(sent(&[100; 10], one * 10 - 10), (1..=9).collect::<Vec<_>>());
    assert_eq!(sent(&[100; 10], one * 3 + one / 2), vec![1, 2, 3]);
}

#[test]
fn an_entry_larger_than_the_bound_travels_alone() {
    let most = size(&entry(1, 100)) * 4;
    assert_eq!(sent(&[most, 100, 100], most), vec![1]);
    assert_eq!(sent(&[100, most, 100], most), vec![1]);
}

#[test]
fn nothing_to_send_stays_nothing() {
    assert!(sent(&[], 1).is_empty());
}

#[test]
fn the_size_counted_is_the_size_sent() {
    let request = request(&[10, 2000, 30]);
    let counted: usize = request.entries.iter().map(size).sum();
    let sent = serde_json::to_vec(&request.entries).unwrap().len();
    assert_eq!(counted + request.entries.len() + 1, sent);
}
