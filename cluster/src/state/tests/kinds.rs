//! The kinds held as tables beyond the accounts, through the changes that
//! write them: after every change each index agrees with a scan, what the
//! change touched turns a copy of the rows before into the rows after, a
//! copy taken before the change is left as it was, and every read that
//! became a key or index read finds the row the walk of the list found.

use std::collections::BTreeMap;

use crate::apply::Outcome;
use crate::proto;
use crate::proto::change::Change;
use crate::state::table::{Has, Index};
use crate::state::{Held, Kind, Rows, SessionByPerson, Sessions, State, Table, Touched};

/// Index `I` of `table` as a scan of every row works it out.
fn scanned<K: Kind, I: Index<K>>(table: &Table<K>) -> Vec<(I::Value, Vec<K::Key>)> {
    let mut by: BTreeMap<I::Value, Vec<K::Key>> = BTreeMap::new();
    for row in table.scan(..) {
        for value in I::values(row) {
            by.entry(value).or_default().push(K::key(row));
        }
    }
    for keys in by.values_mut() {
        keys.sort();
        keys.dedup();
    }
    by.into_iter().collect()
}

pub(super) fn agrees<K: Kind, I: Index<K>>(table: &Table<K>, what: &str)
where
    K::Indexes: Has<K, I>,
{
    assert_eq!(
        table.entries::<I>(),
        scanned::<K, I>(table),
        "{what}: index {} against a scan",
        I::NAME
    );
}

/// The rows of `K` by place.
fn placed<K: Held>(state: &State) -> BTreeMap<u64, K::Row> {
    state
        .table::<K>()
        .placed()
        .map(|(at, row)| (at, row.clone()))
        .collect()
}

/// A copy of `before`'s rows of `K`, kept by place, with what `touched`
/// says of `K` applied to it and nothing else, is `after`'s rows.
pub(super) fn follows<K: Held>(before: &State, after: &State, touched: &Touched, what: &str) {
    let mut kept = placed::<K>(before);
    match touched.of::<K>() {
        None => {}
        Some(Rows::Whole) => panic!("{what}: a change never takes {} in whole", K::FIELD),
        Some(Rows::Changed(changed)) => {
            for wrote in changed.values() {
                if let Some(gone) = &wrote.before {
                    kept.remove(&gone.at);
                }
                if let Some(made) = &wrote.after {
                    kept.insert(made.at, made.row.clone());
                }
            }
        }
    }
    assert_eq!(
        kept,
        placed::<K>(after),
        "{what}: {} followed by what it touched",
        K::FIELD
    );
}

/// `change` applied to `state` as a node applies it, with what it touched,
/// and the checks every change is held to for `check`'s kinds: `check` is
/// handed the state before, after, and what the change touched.
pub(super) fn applied(
    state: &mut State,
    change: Change,
    check: impl Fn(&State, &State, &Touched),
) -> Outcome {
    let _ = state.take_touched();
    let before = state.clone();
    let kept = before.encode();
    let noted = crate::apply::apply_noting(
        state,
        proto::Change {
            change: Some(change),
        },
    );
    check(&before, state, &noted.touched);
    assert_eq!(
        before.encode(),
        kept,
        "a copy taken before is left as it was"
    );
    noted.outcome
}

fn xorshift(dice: &mut u64) -> u64 {
    *dice ^= *dice << 13;
    *dice ^= *dice >> 7;
    *dice ^= *dice << 17;
    *dice
}

fn person(id: &str) -> proto::Person {
    proto::Person {
        id: id.into(),
        email: format!("{id}@example.com"),
        name: None,
    }
}

fn start(hash: u8, who: &str, until: i64) -> Change {
    Change::StartSession(proto::StartSession {
        person: Some(person(who)),
        hash: vec![hash],
        until: Some(prost_types::Timestamp {
            seconds: until,
            nanos: 0,
        }),
    })
}

/// The newest session of `who` as control found it when the sessions were
/// a list: walked from the end, the first of theirs.
fn walked<'a>(state: &'a State, who: &str) -> Option<&'a proto::KeptSession> {
    let all: Vec<&proto::KeptSession> = state.table::<Sessions>().in_order().collect();
    all.into_iter().rev().find(|session| {
        session
            .person
            .as_ref()
            .is_some_and(|person| person.id == who)
    })
}

fn sessions_hold(before: &State, after: &State, touched: &Touched) {
    agrees::<Sessions, SessionByPerson>(after.table::<Sessions>(), "sessions");
    follows::<Sessions>(before, after, touched, "sessions");
    for who in ["ada", "bob", "cy"] {
        assert_eq!(
            after.table::<Sessions>().newest_of(who),
            walked(after, who),
            "the newest session of {who}"
        );
    }
}

#[test]
fn a_person_s_newest_session_is_the_last_started_whatever_its_hash() {
    let mut state = State::default();
    for (hash, who) in [(9, "ada"), (4, "bob"), (1, "ada"), (7, "bob"), (5, "ada")] {
        applied(&mut state, start(hash, who, 100), sessions_hold);
    }
    let newest = |state: &State, who: &str| {
        state
            .table::<Sessions>()
            .newest_of(who)
            .map(|session| session.hash.clone())
    };
    assert_eq!(
        newest(&state, "ada"),
        Some(vec![5]),
        "not the lowest or highest hash"
    );
    assert_eq!(newest(&state, "bob"), Some(vec![7]));
    applied(&mut state, start(9, "ada", 200), sessions_hold);
    assert_eq!(
        newest(&state, "ada"),
        Some(vec![9]),
        "a start again moves it last"
    );
    assert_eq!(
        state
            .table::<Sessions>()
            .in_order()
            .map(|session| session.hash[0])
            .collect::<Vec<_>>(),
        [4, 1, 7, 5, 9]
    );
    applied(
        &mut state,
        Change::SignOut(proto::SignOut {
            person: "ada".into(),
            hash: vec![9],
        }),
        sessions_hold,
    );
    assert_eq!(
        newest(&state, "ada"),
        Some(vec![5]),
        "signed out, the one before"
    );
    assert_eq!(newest(&state, "cy"), None);
}

#[test]
fn sessions_started_and_signed_out_keep_their_index_their_touched_and_their_copies() {
    let mut state = State::default();
    let mut dice = 11u64;
    for _ in 0..1_500 {
        let roll = xorshift(&mut dice);
        let hash = (roll % 23) as u8;
        let who = ["ada", "bob", "cy"][(roll / 23 % 3) as usize];
        let change = match roll / 69 % 3 {
            0 => Change::SignOut(proto::SignOut {
                person: who.into(),
                hash: vec![hash],
            }),
            _ => start(hash, who, (roll % 1_000) as i64),
        };
        applied(&mut state, change, sessions_hold);
    }
    assert!(!state.table::<Sessions>().is_empty());
}

fn at(seconds: i64) -> Option<prost_types::Timestamp> {
    Some(prost_types::Timestamp { seconds, nanos: 0 })
}

/// Whether a waiting row lasting `until` is still kept by a change made at
/// `made`, as the waiting changes judge it.
fn lasts(until: Option<&prost_types::Timestamp>, made: Option<&prost_types::Timestamp>) -> bool {
    let at = |time: Option<&prost_types::Timestamp>| time.map(|time| (time.seconds, time.nanos));
    match (at(until), at(made)) {
        (Some(until), Some(made)) => until > made,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

#[test]
fn sign_ins_begun_taken_and_pruned_are_the_list_they_were_row_for_row() {
    let mut state = State::default();
    let mut list: Vec<proto::SignInAttempt> = Vec::new();
    let mut dice = 5u64;
    let mut clock = 1_000i64;
    for _ in 0..1_500 {
        let roll = xorshift(&mut dice);
        clock += (roll % 7) as i64;
        let id = format!("a{}", roll % 17);
        let made = at(clock);
        let change = match roll / 17 % 3 {
            0 => Change::TakeSignIn(proto::TakeSignIn {
                attempt: id.clone(),
                made,
            }),
            _ => Change::BeginSignIn(proto::BeginSignIn {
                attempt: Some(proto::SignInAttempt {
                    id: id.clone(),
                    nonce: format!("n{roll}"),
                    until: at(clock + (roll % 60) as i64),
                }),
                made,
            }),
        };
        list.retain(|attempt| lasts(attempt.until.as_ref(), made.as_ref()));
        let outcome = applied(&mut state, change.clone(), |before, after, touched| {
            follows::<crate::state::Attempts>(before, after, touched, "attempts");
        });
        match change {
            Change::BeginSignIn(begin) => {
                let attempt = begin.attempt.expect("an attempt");
                list.retain(|known| known.id != attempt.id);
                list.push(attempt);
                assert!(matches!(outcome, Outcome::Done(_)));
            }
            Change::TakeSignIn(take) => {
                match list.iter().position(|known| known.id == take.attempt) {
                    Some(found) => {
                        let taken = list.remove(found);
                        let Outcome::Done(answer) = outcome else {
                            panic!("refused a sign-in that waits");
                        };
                        assert_eq!(answer.decode::<proto::SignInAttempt>().ok(), Some(taken));
                    }
                    None => assert!(matches!(outcome, Outcome::Refused(_))),
                }
            }
            _ => unreachable!(),
        }
        assert_eq!(
            state
                .table::<crate::state::Attempts>()
                .in_order()
                .cloned()
                .collect::<Vec<_>>(),
            list,
            "the attempts, in the list's order"
        );
    }
}
