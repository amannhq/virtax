use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use super::{MOST_BYTES, MOST_CHANGES, Sender};
use crate::proto::{self, change::Change as Kind};
use crate::{Agreed, LARGEST_CHANGE, Position};

/// A change agreed at `at` that is `bytes` long, as the cluster writes it.
fn change(at: u64, bytes: usize) -> Agreed {
    let named = |name: String| proto::Change {
        change: Some(Kind::CreateNetwork(proto::CreateNetwork {
            id: format!("net-{at}"),
            made: None,
            described: Some(virtax_machine::proto::Described {
                name: Some(name),
                labels: None,
                tags: None,
            }),
            range: None,
        })),
    };
    let mut name = bytes.saturating_sub(prost::Message::encoded_len(&named(String::new())));
    let mut change = named("n".repeat(name));
    while prost::Message::encoded_len(&change) > bytes && name > 0 {
        name -= 1;
        change = named("n".repeat(name));
    }
    Agreed {
        change,
        at: Position(at),
        trace: None,
    }
}

fn at(agreed: Result<Agreed, RecvError>) -> u64 {
    agreed.expect("a change").at.0
}

#[tokio::test]
async fn the_changes_held_stay_within_their_bytes_when_each_is_the_largest() {
    let told = Sender::new();
    let mut slow = told.subscribe();
    let mut keeping_up = told.subscribe();
    let count = 40;
    for index in 1..=count {
        told.send(change(index, LARGEST_CHANGE));
        let (changes, bytes) = told.holding();
        assert!(
            bytes <= MOST_BYTES,
            "{changes} changes of {bytes} bytes held after {index}"
        );
        assert_eq!(at(keeping_up.recv().await), index);
    }
    let (held, _) = told.holding();
    assert!(held > 0);
    assert_eq!(held, MOST_BYTES / LARGEST_CHANGE);
    let missed = count - held as u64;
    assert_eq!(slow.recv().await, Err(RecvError::Lagged(missed)));
    for index in missed + 1..=count {
        assert_eq!(at(slow.recv().await), index);
    }
    assert_eq!(slow.try_recv(), Err(TryRecvError::Empty));
    drop(told);
    assert_eq!(slow.recv().await, Err(RecvError::Closed));
    assert_eq!(keeping_up.recv().await, Err(RecvError::Closed));
}

#[tokio::test]
async fn small_changes_are_held_up_to_their_number() {
    let told = Sender::new();
    let mut slow = told.subscribe();
    let count = MOST_CHANGES as u64 + 100;
    for index in 1..=count {
        told.send(change(index, 64));
    }
    assert_eq!(told.holding().0, MOST_CHANGES);
    assert_eq!(slow.recv().await, Err(RecvError::Lagged(100)));
    assert_eq!(at(slow.recv().await), 101);
}

#[tokio::test]
async fn a_follower_hears_only_what_is_told_after_it_follows_and_waits_for_it() {
    let told = Sender::new();
    told.send(change(1, 64));
    let mut follower = told.subscribe();
    let waiting = tokio::spawn(async move { at(follower.recv().await) });
    tokio::task::yield_now().await;
    told.send(change(2, 64));
    assert_eq!(waiting.await.expect("heard"), 2);
}

#[tokio::test]
async fn a_change_larger_than_every_bound_is_still_told() {
    let told = Sender::new();
    let mut follower = told.subscribe();
    told.send(change(1, MOST_BYTES + 1));
    assert_eq!(told.holding().0, 1);
    assert_eq!(at(follower.recv().await), 1);
}

#[tokio::test]
async fn a_change_every_follower_heard_is_let_go() {
    let told = Sender::new();
    let mut first = told.subscribe();
    let mut second = told.subscribe();
    for index in 1..=3 {
        told.send(change(index, LARGEST_CHANGE));
    }
    assert_eq!(told.holding().0, 3);
    for index in 1..=3 {
        assert_eq!(at(first.recv().await), index);
    }
    assert_eq!(told.holding().0, 3, "the second follower has heard none");
    assert_eq!(at(second.recv().await), 1);
    assert_eq!(told.holding().0, 2);
    drop(second);
    assert_eq!(told.holding(), (0, 0));
}

#[tokio::test]
async fn nothing_is_held_while_no_one_follows() {
    let told = Sender::new();
    told.send(change(1, LARGEST_CHANGE));
    assert_eq!(told.holding(), (0, 0));
    let mut follower = told.subscribe();
    told.send(change(2, 64));
    assert_eq!(at(follower.recv().await), 2);
    assert_eq!(told.holding(), (0, 0));
}
