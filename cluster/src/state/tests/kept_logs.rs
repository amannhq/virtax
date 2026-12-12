//! The state kept row by row follows every change of the same_state logs:
//! over every seed and the rules 1 to 4, after every keep the store read back
//! is the state at its position, in the canonical form with each kind's rows
//! in one order (each row read back decoded, so a map inside a row counts by
//! its entries, never by the order they were written in), and so is a store
//! opened again; and a keep writes exactly the rows the changes since the
//! last keep touched, beside the rest written whole. The pool's places are
//! compared as runs, at every rules: the store keeps them as runs, which is
//! what they are from the fifth rules, where a node restarted from its store
//! lists them otherwise than one that was not; below the fifth rules the
//! store holds no node's state, so there is no list of a node's to hold it
//! to.

#[path = "../../../tests/same_state/canonical.rs"]
#[allow(
    clippy::duplicate_mod,
    reason = "the node's own run of the logs (raft::machine) loads it too, where this module cannot reach"
)]
mod canonical;
#[path = "../../../tests/same_state/generator.rs"]
#[allow(
    dead_code,
    clippy::duplicate_mod,
    reason = "the keeper's test uses a part of it; the node's own run of the logs loads it too"
)]
mod generator;

use openraft::type_config::alias::{CommittedLeaderIdOf, LogIdOf};
use openraft::vote::RaftLeaderId;
use virtax_machine::proto as model;

use super::super::keeper::{Keeper, KeptAt};
use super::super::keys::Kept;
use super::super::keys::{EachKept, each_kept};
use super::super::{Rows, State, Tables, Touched};
use crate::apply::apply_noting;
use crate::proto;
use crate::raft::Types;

/// A whole agreed state written out, given to the canonical form as a
/// message.
#[derive(Debug, Clone, Default, PartialEq)]
struct Whole(Vec<u8>);

impl prost::Message for Whole {
    fn encode_raw(&self, into: &mut impl prost::bytes::BufMut) {
        into.put_slice(&self.0);
    }

    fn merge_field(
        &mut self,
        number: u32,
        wire: prost::encoding::WireType,
        from: &mut impl prost::bytes::Buf,
        context: prost::encoding::DecodeContext,
    ) -> Result<(), prost::DecodeError> {
        prost::encoding::skip_field(wire, number, from, context)
    }

    fn encoded_len(&self) -> usize {
        self.0.len()
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

/// The state written out but its pool's places, which are compared as runs.
fn whole(state: &State) -> Whole {
    Whole(state.encode_but(&[<super::super::PoolPlaces as super::super::Field>::FIELD]))
}

/// How many run rows a keep writes when the places' runs were `before` and
/// are `after`: a run new or changed is put, a run gone is taken out.
fn runs_written(before: &super::super::runs::Runs, after: &super::super::runs::Runs) -> u64 {
    let before: std::collections::BTreeMap<_, _> = before.rows().collect();
    let after: std::collections::BTreeMap<_, _> = after.rows().collect();
    let put = after
        .iter()
        .filter(|(key, run)| before.get(*key) != Some(*run))
        .count();
    let removed = before
        .keys()
        .filter(|key| !after.contains_key(*key))
        .count();
    (put + removed) as u64
}

const STEPS: usize = 1_500;
const SEEDS: [u64; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 9];
const RULES: [u32; 4] = [1, 2, 3, 4];

/// As same_state's: no steps before the coverage for seed 9.
fn steps(seed: u64) -> usize {
    match seed {
        9 => 0,
        _ => STEPS,
    }
}

fn at(index: u64) -> KeptAt {
    KeptAt {
        applied: Some(LogIdOf::<Types>::new(
            CommittedLeaderIdOf::<Types>::new(1, 1),
            index,
        )),
        membership: Default::default(),
    }
}

/// How many rows a keep of `touched` writes for the kinds kept row by row:
/// those it names, and every row `state` holds of a kind taken in whole.
struct Counting<'a> {
    touched: &'a Touched,
    state: &'a State,
    rows: u64,
}

impl EachKept for Counting<'_> {
    type Error = std::convert::Infallible;

    fn kind<K: Kept>(&mut self) -> Result<(), Self::Error> {
        self.rows += match self.touched.of::<K>() {
            None => 0,
            Some(Rows::Changed(written)) => written.len() as u64,
            Some(Rows::Whole) => self.state.rows_of(K::FIELD).unwrap_or_default() as u64,
        };
        Ok(())
    }
}

fn written_rows(touched: &Touched, state: &State) -> u64 {
    let mut counting = Counting {
        touched,
        state,
        rows: 0,
    };
    let Ok(()) = each_kept(&mut counting);
    counting.rows
}

/// A small generator of when to keep: after 1 to 9 changes, drawn from the
/// seed, so that keeps hold one change or several laid over one another.
struct Every(u64);

impl Every {
    fn next(&mut self) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 61).unwrap_or_default() + 1
    }
}

struct Ran {
    keeps: u64,
    rows: u64,
    rest: u64,
}

fn run(unordered: &canonical::Shape, seed: u64, rules: u32) -> Ran {
    let dir = tempfile::tempdir().expect("a directory");
    let place = dir.path().join("state");
    let mut keeper = Keeper::open(&place).expect("a store");
    let mut state =
        State::decode(&generator::start(rules, seed)).expect("a start the harness wrote reads");
    let mut pending = state.take_touched();
    let mut every = Every(seed * 31 + u64::from(rules));
    let mut until = 0;
    let mut keep_after = every.next();
    let mut ran = Ran {
        keeps: 0,
        rows: 0,
        rest: 0,
    };
    let mut runs_kept = super::super::runs::Runs::default();
    let changes = generator::generated(seed, steps(seed), rules);
    let last = changes.len();
    for (index, change) in (1..).zip(changes) {
        let noted = apply_noting(&mut state, change);
        pending.then(noted.touched);
        until += 1;
        if until < keep_after && index != last {
            continue;
        }
        until = 0;
        keep_after = every.next();
        let touched = std::mem::take(&mut pending);
        let rows = written_rows(&touched, &state) + runs_written(&runs_kept, state.runs());
        runs_kept = state.runs().clone();
        let wrote = keeper
            .keep(&at(index as u64), &touched, &state)
            .expect("kept");
        assert_eq!(
            wrote.put + wrote.removed,
            rows,
            "seed {seed}, rules {rules}, change {index}: a keep writes the rows touched"
        );
        ran.keeps += 1;
        ran.rows += rows;
        ran.rest = ran.rest.max(wrote.rest);
        if ran.keeps.is_multiple_of(97) {
            drop(keeper);
            keeper = Keeper::open(&place).expect("opens again");
        }
        let Some((kept_at, kept)) = keeper.read_in_key_order().expect("reads") else {
            panic!("seed {seed}, rules {rules}: the store holds nothing");
        };
        assert_eq!(kept_at, at(index as u64));
        assert_eq!(
            canonical::canonical_unordered(unordered, &whole(&kept)),
            canonical::canonical_unordered(unordered, &whole(&state)),
            "seed {seed}, rules {rules}, change {index}: the store read back is the state"
        );
        assert_eq!(
            kept.runs(),
            state.runs(),
            "seed {seed}, rules {rules}, change {index}: the places read back are the state's runs"
        );
    }
    drop(keeper);
    let keeper = Keeper::open(&place).expect("opens again");
    let Some((_, kept)) = keeper.read_in_key_order().expect("reads") else {
        panic!("seed {seed}, rules {rules}: the store holds nothing");
    };
    assert_eq!(
        canonical::canonical_unordered(unordered, &whole(&kept)),
        canonical::canonical_unordered(unordered, &whole(&state)),
        "seed {seed}, rules {rules}: the store opened again is the last state"
    );
    assert_eq!(
        kept.runs(),
        state.runs(),
        "seed {seed}, rules {rules}: the places opened again are the last state's runs"
    );
    ran
}

#[test]
fn the_store_follows_every_change_of_the_generated_logs() {
    let unordered = canonical::Shape::of(&canonical::descriptors()).unordered();
    let runs: Vec<(u64, u32, Ran)> = std::thread::scope(|scope| {
        let unordered = &unordered;
        let started: Vec<_> = SEEDS
            .iter()
            .flat_map(|seed| RULES.iter().map(move |rules| (*seed, *rules)))
            .map(|(seed, rules)| scope.spawn(move || (seed, rules, run(unordered, seed, rules))))
            .collect();
        started
            .into_iter()
            .map(|run| run.join().expect("a run"))
            .collect()
    });
    assert_eq!(runs.len(), SEEDS.len() * RULES.len());
    for (seed, rules, ran) in &runs {
        println!(
            "virtax-try: seed {seed}, rules {rules}: {} keeps, {} rows written, the rest at most {} bytes",
            ran.keeps, ran.rows, ran.rest
        );
    }
}

/// Which kinds held as tables have a map inside their rows, at any depth:
/// a row whose bytes another node may write in another order. The store's
/// tests compare such rows decoded.
#[test]
fn the_rows_with_a_map_inside_are_listed() {
    use prost_reflect::{Kind, MessageDescriptor};
    fn maps(message: &MessageDescriptor, seen: &mut Vec<String>) -> Vec<String> {
        if seen.contains(&message.full_name().to_owned()) {
            return Vec::new();
        }
        seen.push(message.full_name().to_owned());
        let mut found = Vec::new();
        for field in message.fields() {
            if field.is_map() {
                found.push(format!("{}.{}", message.name(), field.name()));
            }
            if let Kind::Message(inner) = field.kind() {
                found.extend(maps(&inner, seen));
            }
        }
        found
    }
    let pool = canonical::descriptors();
    let state = pool
        .get_message_by_name("virtax.cluster.State")
        .expect("the state's descriptor");
    for field in Tables::FIELDS {
        let held = state
            .get_field_by_name(field)
            .expect("a field of the state");
        let found = match held.kind() {
            Kind::Message(row) => maps(&row, &mut Vec::new()),
            _ => Vec::new(),
        };
        println!("virtax-try: {field}: maps inside its rows: {found:?}");
    }
}

/// From the fifth rules the pool's places are their runs: a node restarted
/// from its store, which lists its places anew from the runs (no free place,
/// each place once, in the order of their keys), answers every change as a
/// node that was not restarted does, and ends with every table and the
/// places' runs the same. Each seed's generated log runs at the fifth rules
/// on two nodes; the one with a store keeps every seven changes and is
/// opened again from its store halfway.
/// What applying a change came to, written out the one way (the entries of
/// each map in one order), as same_state compares it.
fn told(shape: &canonical::Shape, outcome: &crate::apply::Outcome) -> Vec<u8> {
    let (name, said, bytes) = match outcome {
        crate::apply::Outcome::Done(answer) => (&answer.type_name, String::new(), &answer.bytes),
        crate::apply::Outcome::Refused(refusal) => (
            &refusal.detail_type,
            refusal.reason.clone(),
            &refusal.detail,
        ),
    };
    let mut told = format!("{name} {said} ").into_bytes();
    told.extend(canonical::canonical_message(shape, name, bytes));
    told
}

/// Every occurrence of field `number` in `bytes`, as written.
fn field_of(bytes: &[u8], number: u32) -> Vec<u8> {
    let mut left = bytes;
    let mut found = Vec::new();
    while !left.is_empty() {
        let start = bytes.len() - left.len();
        let (field, wire) = prost::encoding::decode_key(&mut left).expect("a key");
        prost::encoding::skip_field(
            wire,
            field,
            &mut left,
            prost::encoding::DecodeContext::default(),
        )
        .expect("a field");
        if field == number {
            found.extend_from_slice(&bytes[start..bytes.len() - left.len()]);
        }
    }
    found
}

/// Two states written whole the same: the pool's places (field 16) byte for
/// byte, and the whole once each map's entries are put in one order (a map
/// is written in the order of a hash map, which no two copies share).
fn written_alike(shape: &canonical::Shape, one: &State, other: &State, said: &str) {
    let (one, other) = (one.encode(), other.encode());
    assert_eq!(
        field_of(&one, 16),
        field_of(&other, 16),
        "{said}: the places written"
    );
    assert_eq!(
        canonical::canonical(shape, &Whole(one)),
        canonical::canonical(shape, &Whole(other)),
        "{said}: the state written whole"
    );
}

#[test]
fn a_node_restarted_from_its_store_at_the_fifth_rules_answers_as_one_that_was_not() {
    let shape = canonical::Shape::of(&canonical::descriptors());
    let mut listed_otherwise = 0;
    for seed in SEEDS {
        let dir = tempfile::tempdir().expect("a directory");
        let place = dir.path().join("state");
        let start =
            State::decode(&generator::start(5, seed)).expect("a start the harness wrote reads");
        let mut steady = start.clone();
        let mut restarted = start;
        let mut keeper = Keeper::open(&place).expect("a store");
        let mut pending = restarted.take_touched();
        let changes = generator::generated(seed, steps(seed), 5);
        let half = changes.len() / 2;
        for (index, change) in (1..).zip(changes) {
            let answered = apply_noting(&mut steady, change.clone());
            let noted = apply_noting(&mut restarted, change);
            assert_eq!(
                told(&shape, &noted.outcome),
                told(&shape, &answered.outcome),
                "seed {seed}, change {index}: the restarted node answers as the other"
            );
            pending.then(noted.touched);
            if index % 7 == 0 || index == half {
                let touched = std::mem::take(&mut pending);
                keeper
                    .keep(&at(index as u64), &touched, &restarted)
                    .expect("kept");
                if index > half {
                    written_alike(
                        &shape,
                        &restarted,
                        &steady,
                        &format!("seed {seed}, change {index}"),
                    );
                }
            }
            if index == half {
                drop(keeper);
                keeper = Keeper::open(&place).expect("opens again");
                let (kept_at, read) = keeper.read().expect("reads").expect("a state kept");
                assert_eq!(kept_at, at(index as u64));
                restarted = read;
                pending = restarted.take_touched();
                if restarted.segments().iter().ne(steady.segments().iter()) {
                    listed_otherwise += 1;
                }
                assert!(
                    restarted == steady,
                    "seed {seed}: opened again from the store, the same state: {:?}",
                    restarted.differing_tables(&steady)
                );
                written_alike(
                    &shape,
                    &restarted,
                    &steady,
                    &format!("seed {seed}, opened again"),
                );
            }
        }
        assert!(
            restarted == steady,
            "seed {seed}: every table and the places' runs the same at the end: {:?}",
            restarted.differing_tables(&steady)
        );
        assert_eq!(
            restarted.runs(),
            steady.runs(),
            "seed {seed}: the places' runs"
        );
        written_alike(
            &shape,
            &restarted,
            &steady,
            &format!("seed {seed}, at the end"),
        );
    }
    assert!(
        listed_otherwise > 0,
        "no restart listed the places otherwise than the node that was not restarted: the test proves nothing"
    );
}
