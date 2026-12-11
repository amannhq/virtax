//! Which outcomes depend on the order of the state's own lists. Over the
//! same_state test's generated logs, every change is applied to the state
//! as the log left it and again to the same state with one of its lists put
//! in another order (reversed, and shuffled by the seed), and once more with
//! every map built anew so that it iterates in another order. The outcome
//! and the state each version left are compared with the state's own lists
//! put in one order (`canonical_unordered`): a difference is a place where
//! where a thing sits in a list, not what the list holds, decides.
//!
//! cargo run --release -p virtax-cluster --example order [STEPS]
//!
//! It prints, for each kind of change and each list, how many of the changes
//! tried came out otherwise, with the first such change, and the lists that
//! never decided anything.

#![allow(
    deprecated,
    reason = "a tool that puts the agreed state's own lists in other orders"
)]

#[path = "../tests/same_state/canonical.rs"]
mod canonical;
#[path = "../tests/same_state/generator.rs"]
mod generator;

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};
use virtax_cluster::apply::{Outcome, apply};
use virtax_cluster::proto;
use virtax_machine::proto as model;

const SEEDS: [u64; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
const RULES: [u32; 2] = [1, 4];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum How {
    Reversed,
    Shuffled,
    MapsAnew,
}

macro_rules! lists {
    ($($list:ident),* $(,)?) => {
        const LISTS: &[&str] = &[$(stringify!($list)),*];

        fn length(state: &proto::State, list: &str) -> usize {
            match list {
                $(stringify!($list) => state.$list.len(),)*
                _ => 0,
            }
        }

        fn reorder(state: &mut proto::State, list: &str, how: How, dice: &mut u64) {
            match list {
                $(stringify!($list) => reordered(&mut state.$list, how, dice),)*
                _ => {}
            }
        }
    };
}

lists!(
    members,
    machines,
    networks,
    disks,
    points,
    ranges,
    ports,
    gateways,
    hosts,
    zones,
    certificates,
    own_names,
    stores,
    keys,
    challenges,
    volumes,
    layers,
    taken,
    regions,
    sessions,
    attempts,
    pairings,
    making,
    images,
    listeners,
    reported,
    credentials,
);

fn reordered<T>(items: &mut [T], how: How, dice: &mut u64) {
    match how {
        How::Reversed => items.reverse(),
        How::Shuffled => {
            for at in (1..items.len()).rev() {
                *dice ^= *dice << 13;
                *dice ^= *dice >> 7;
                *dice ^= *dice << 17;
                let other = (*dice % (at as u64 + 1)) as usize;
                items.swap(at, other);
            }
        }
        How::MapsAnew => {}
    }
}

/// Every map of the state built anew, from its entries in reverse, so that
/// it iterates in another order.
fn maps_anew(state: &mut proto::State) {
    fn anew<K: std::hash::Hash + Eq, V>(map: &mut std::collections::HashMap<K, V>) {
        let entries: Vec<(K, V)> = map.drain().collect();
        *map = entries.into_iter().rev().collect();
    }
    anew(&mut state.control_builds);
    anew(&mut state.carried);
    anew(&mut state.point_on);
    anew(&mut state.pools);
    anew(&mut state.pool_sizes);
    anew(&mut state.called_off);
    anew(&mut state.asked_on);
    anew(&mut state.control_applies);
}

fn maps(state: &proto::State) -> usize {
    [
        state.control_builds.len(),
        state.carried.len(),
        state.point_on.len(),
        state.pools.len(),
        state.pool_sizes.len(),
        state.called_off.len(),
        state.asked_on.len(),
        state.control_applies.len(),
    ]
    .into_iter()
    .max()
    .unwrap_or(0)
}

fn kind(change: &proto::Change) -> String {
    let name = |debug: String| {
        debug
            .trim_start_matches("Some(")
            .split(['(', ' ', '{'])
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    match &change.change {
        Some(proto::change::Change::Reported(reported)) => {
            format!("Reported::{}", name(format!("{:?}", reported.reported)))
        }
        other => name(format!("{other:?}")),
    }
}

/// The whole outcome, written out the one way.
fn told(shape: &canonical::Shape, outcome: &Outcome) -> [u8; 32] {
    let mut said = Sha256::new();
    match outcome {
        Outcome::Done(answer) => {
            said.update(answer.type_name.as_bytes());
            said.update(canonical::canonical_message(
                shape,
                &answer.type_name,
                &answer.bytes,
            ));
        }
        Outcome::Refused(refusal) => {
            said.update(refusal.reason.as_bytes());
            said.update(refusal.detail_type.as_bytes());
            said.update(canonical::canonical_message(
                shape,
                &refusal.detail_type,
                &refusal.detail,
            ));
        }
    }
    said.finalize().into()
}

/// For each (kind of change, list, how): changes tried, outcomes that came
/// out otherwise, states that came out otherwise, and the first such change.
type Tally = BTreeMap<(String, &'static str, How), (usize, usize, usize, Option<String>)>;

fn run(
    shape: &canonical::Shape,
    unordered: &canonical::Shape,
    seed: u64,
    rules: u32,
    steps: usize,
) -> Tally {
    let mut tally = Tally::new();
    let mut state = virtax_cluster::state::State::decode(&generator::start(rules, seed))
        .expect("a start the harness wrote reads")
        .into_rest();
    let mut dice = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    for (at, change) in generator::generated(seed, steps).into_iter().enumerate() {
        let mut after = state.clone();
        let outcome = apply(&mut after, change.clone());
        let want = (
            told(shape, &outcome),
            canonical::canonical_unordered(unordered, &after),
        );
        let kind = kind(&change);
        let mut tries: Vec<(&'static str, How)> = Vec::new();
        for list in LISTS {
            if length(&state, list) >= 2 {
                tries.push((list, How::Reversed));
                tries.push((list, How::Shuffled));
            }
        }
        if maps(&state) >= 2 {
            tries.push(("(maps)", How::MapsAnew));
        }
        for (list, how) in tries {
            let mut other = state.clone();
            match how {
                How::MapsAnew => maps_anew(&mut other),
                _ => reorder(&mut other, list, how, &mut dice),
            }
            let outcome = apply(&mut other, change.clone());
            let told_differs = told(shape, &outcome) != want.0;
            let state_differs = canonical::canonical_unordered(unordered, &other) != want.1;
            let entry = tally.entry((kind.clone(), list, how)).or_default();
            entry.0 += 1;
            entry.1 += usize::from(told_differs);
            entry.2 += usize::from(state_differs);
            if (told_differs || state_differs) && entry.3.is_none() {
                entry.3 = Some(format!("seed {seed}, rules {rules}, change {at}"));
            }
        }
        state = after;
    }
    tally
}

fn main() {
    let steps: usize = std::env::args()
        .nth(1)
        .and_then(|steps| steps.parse().ok())
        .unwrap_or(1_500);
    let shape = canonical::Shape::of(&canonical::descriptors());
    let unordered = shape.unordered();
    let _ = model::Phase::Running;
    let tallies: Vec<Tally> = std::thread::scope(|scope| {
        let (shape, unordered) = (&shape, &unordered);
        let started: Vec<_> = SEEDS
            .iter()
            .flat_map(|seed| RULES.iter().map(move |rules| (*seed, *rules)))
            .map(|(seed, rules)| scope.spawn(move || run(shape, unordered, seed, rules, steps)))
            .collect();
        started
            .into_iter()
            .map(|run| run.join().expect("a run"))
            .collect()
    });
    let mut all = Tally::new();
    for tally in tallies {
        for (key, (tried, told, state, first)) in tally {
            let entry = all.entry(key).or_default();
            entry.0 += tried;
            entry.1 += told;
            entry.2 += state;
            if entry.3.is_none() {
                entry.3 = first;
            }
        }
    }
    let mut deciding: BTreeSet<&'static str> = BTreeSet::new();
    let mut tried_lists: BTreeSet<&'static str> = BTreeSet::new();
    println!("change kind | list | how | tried | outcome otherwise | state otherwise | first");
    for ((kind, list, how), (tried, told, state, first)) in &all {
        tried_lists.insert(list);
        if *told + *state > 0 {
            deciding.insert(list);
            println!(
                "{kind} | {list} | {how:?} | {tried} | {told} | {state} | {}",
                first.as_deref().unwrap_or_default()
            );
        }
    }
    let never: Vec<&&str> = tried_lists.difference(&deciding).collect();
    let untried: Vec<&&str> = LISTS
        .iter()
        .filter(|list| !tried_lists.contains(*list))
        .collect();
    println!("lists whose order decided nothing: {never:?}");
    println!("lists never long enough to try: {untried:?}");
}
