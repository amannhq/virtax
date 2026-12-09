//! Counts, per pool volume, the pool's places a kept state lists: how many,
//! how many free, held and sealed, how many are named more than once, and how
//! many lie off the grid of segments: held ones off their holder's segment
//! size (as the cluster reckons it, `apply::segment_of`), and any off the
//! smallest segment size a worker uses. It opens the
//! keep read only and prints counts and segment sizes, nothing else of the
//! state.
//!
//! cargo run --release -p virtax-cluster --example places -- STATE.sqlite

#![allow(
    deprecated,
    reason = "a tool that reads an agreed state's places from a keep, whole"
)]

use std::collections::{BTreeMap, BTreeSet};

use prost::Message;
use rusqlite::{Connection, OpenFlags};
use virtax_cluster::proto::{State, segment::Use};

#[derive(Default)]
struct Counted {
    places: u64,
    free: u64,
    held: u64,
    sealed: u64,
    named_again: u64,
    held_off_holder: u64,
    held_holder_unknown: u64,
    off_smallest: u64,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("places STATE.sqlite: the keep's state.sqlite, or a copy of it")?;
    let keep = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let bytes: Vec<u8> = keep.query_row("SELECT state FROM kept", [], |row| row.get(0))?;
    let state = State::decode(bytes.as_slice())?;
    let sizes: BTreeMap<&str, u64> = state
        .pools
        .iter()
        .map(|(worker, pool)| {
            (
                worker.as_str(),
                virtax_cluster::apply::segment_of(&state, pool),
            )
        })
        .collect();
    let smallest = sizes.values().copied().filter(|size| *size != 0).min();
    let mut seen = BTreeSet::new();
    let mut volumes: BTreeMap<&str, Counted> = BTreeMap::new();
    for segment in &state.segments {
        let counted = volumes.entry(segment.on.as_str()).or_default();
        counted.places += 1;
        if !seen.insert((segment.on.as_str(), segment.at)) {
            counted.named_again += 1;
        }
        if smallest.is_some_and(|size| segment.at % size != 0) {
            counted.off_smallest += 1;
        }
        match &segment.r#use {
            Some(Use::Held(held)) => {
                counted.held += 1;
                match sizes.get(held.by.as_str()).filter(|size| **size != 0) {
                    Some(size) if segment.at % size != 0 => counted.held_off_holder += 1,
                    Some(_) => {}
                    None => counted.held_holder_unknown += 1,
                }
            }
            Some(Use::Sealed(_)) => counted.sealed += 1,
            Some(Use::Free(_)) | None => counted.free += 1,
        }
    }
    println!(
        "rules {}, {} places, workers' segment sizes {:?} (smallest {smallest:?})",
        state.rules,
        state.segments.len(),
        sizes.values().collect::<BTreeSet<_>>()
    );
    println!(
        "pool volume: places, free, held, sealed, named more than once, held off the holder's segment size, held by a worker with no size, off the smallest size"
    );
    for (on, counted) in &volumes {
        println!(
            "{on}: {} {} {} {} {} {} {} {}",
            counted.places,
            counted.free,
            counted.held,
            counted.sealed,
            counted.named_again,
            counted.held_off_holder,
            counted.held_holder_unknown,
            counted.off_smallest
        );
    }
    Ok(())
}
