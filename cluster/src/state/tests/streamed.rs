//! A state sent row by row is received as the state it was sent from, and a
//! receiving that is not whole and checked never holds a state.

use std::collections::BTreeMap;

use openraft::type_config::alias::{CommittedLeaderIdOf, LogIdOf};
use openraft::vote::RaftLeaderId;

use super::super::keeper::{Keeper, KeptAt};
use super::super::streamed::{Summed, each_row};
use super::super::{Accounts, State};
use super::account;
use super::holdings::Clashing;
use crate::proto;
use crate::raft::Types;

fn at(index: u64) -> KeptAt {
    KeptAt {
        applied: Some(LogIdOf::<Types>::new(
            CommittedLeaderIdOf::<Types>::new(3, 1),
            index,
        )),
        membership: Default::default(),
    }
}

fn sent() -> State {
    let mut state = State::from(proto::State {
        rules: 5,
        ..Default::default()
    });
    for issuer in ["a", "b", "c", "d"] {
        let Ok(_) = state.put::<Accounts>(account(issuer, "d", 1));
        let _ = state.put::<Clashing>(account(issuer, &format!("x{issuer}"), 2));
    }
    let _ = state.take_touched();
    state
}

type Row = (String, Vec<u8>, Vec<u8>);

fn rows(state: &State) -> (Vec<Row>, BTreeMap<String, u64>, Vec<u8>) {
    let mut rows = Vec::new();
    let mut counts = BTreeMap::new();
    let mut summed = Summed::new();
    assert!(each_row(state, |kind, key, record| {
        summed.add(kind, &key, &record);
        *counts.entry(kind.to_owned()).or_default() += 1;
        rows.push((kind.to_owned(), key, record));
        true
    }));
    (rows, counts, summed.finish())
}

#[test]
fn a_state_sent_row_by_row_is_received_as_the_state_it_was_sent_from() {
    let dir = tempfile::tempdir().expect("a directory");
    let place = dir.path().join("state.receiving");
    let state = sent();
    let (rows, counts, sum) = rows(&state);
    let mut receiving = Keeper::receive(&place).expect("a store to receive in");
    for piece in rows.chunks(3) {
        receiving
            .rows(piece.iter().cloned())
            .expect("a piece written");
    }
    receiving.finish(&at(7), &counts, &sum).expect("checked");
    let Some((kept_at, received)) = Keeper::open(&place).expect("opened").read().expect("read")
    else {
        panic!("the store received holds nothing");
    };
    assert_eq!(kept_at, at(7));
    assert!(received == state, "{:?}", received.differing_tables(&state));
}

#[test]
fn a_receiving_whose_rows_do_not_sum_or_count_as_said_holds_no_state() {
    let state = sent();
    let (rows, counts, sum) = rows(&state);
    let mut wrong_sum = sum.clone();
    wrong_sum[0] ^= 1;
    let mut wrong_counts = counts.clone();
    *wrong_counts.entry(String::from("accounts")).or_default() += 1;
    for (counts, sum) in [(counts, wrong_sum), (wrong_counts, sum)] {
        let dir = tempfile::tempdir().expect("a directory");
        let place = dir.path().join("state.receiving");
        let mut receiving = Keeper::receive(&place).expect("a store to receive in");
        receiving.rows(rows.iter().cloned()).expect("written");
        assert!(receiving.finish(&at(7), &counts, &sum).is_err());
        assert!(
            !matches!(Keeper::open(&place).expect("opened").read(), Ok(Some(_))),
            "a receiving refused holds no state"
        );
    }
}

#[test]
fn a_receiving_stopped_part_way_is_removed_by_the_next() {
    let dir = tempfile::tempdir().expect("a directory");
    let place = dir.path().join("state.receiving");
    let state = sent();
    let (rows, counts, sum) = rows(&state);
    let mut stopped = Keeper::receive(&place).expect("a store to receive in");
    stopped
        .rows(rows.iter().take(2).cloned())
        .expect("a piece written");
    drop(stopped);
    let mut receiving = Keeper::receive(&place).expect("received again");
    receiving.rows(rows.iter().cloned()).expect("written");
    receiving.finish(&at(9), &counts, &sum).expect("checked");
    let Some((_, received)) = Keeper::open(&place).expect("opened").read().expect("read") else {
        panic!("the store received holds nothing");
    };
    assert!(received == state);
}

#[test]
fn rows_of_a_kind_this_build_does_not_keep_are_refused() {
    let dir = tempfile::tempdir().expect("a directory");
    let mut receiving =
        Keeper::receive(&dir.path().join("state.receiving")).expect("a store to receive in");
    assert!(
        receiving
            .rows([(String::from("later"), vec![1], vec![2])])
            .is_err()
    );
}
