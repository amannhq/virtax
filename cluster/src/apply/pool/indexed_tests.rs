//! The places' indexes against a scan after every change of the same_state
//! test's generated logs, and what the pool's reads and writes cost.

use std::collections::BTreeMap;

use super::super::apply_to;
use crate::proto;
use crate::proto::segment::Use;
use crate::state::places::{ByHolder, ByLayer, LayerKey};
use crate::state::{State, cost_of};
use virtax_machine::proto as model;

#[path = "../../../tests/same_state/generator.rs"]
mod generator;

type Scanned = (
    Vec<(LayerKey, Vec<u64>)>,
    Vec<((String, Option<LayerKey>), Vec<u64>)>,
);

fn scanned(state: &State) -> Scanned {
    let mut by_layer = BTreeMap::<LayerKey, Vec<u64>>::new();
    let mut by_holder = BTreeMap::<(String, Option<LayerKey>), Vec<u64>>::new();
    for (position, place) in state.segments().positioned() {
        match &place.r#use {
            Some(Use::Held(held)) => {
                let layer = held.layer.as_ref().map(LayerKey::of);
                if let Some(layer) = layer.clone() {
                    by_layer.entry(layer).or_default().push(position);
                }
                by_holder
                    .entry((held.by.clone(), layer))
                    .or_default()
                    .push(position);
            }
            Some(Use::Sealed(sealed)) => {
                if let Some(layer) = sealed.layer.as_ref() {
                    by_layer
                        .entry(LayerKey::of(layer))
                        .or_default()
                        .push(position);
                }
            }
            Some(Use::Free(_)) | None => {}
        }
    }
    (
        by_layer.into_iter().collect(),
        by_holder.into_iter().collect(),
    )
}

#[test]
fn the_places_indexes_agree_with_a_scan_after_every_change_of_generated_logs() {
    let _ = model::Phase::Running;
    for seed in 1..=8 {
        for rules in 1..=4 {
            let mut state =
                State::decode(&generator::start(rules, seed)).expect("a start the harness wrote");
            for (at, change) in generator::generated(seed, 600).into_iter().enumerate() {
                let _ = apply_to(&mut state, change);
                let (by_layer, by_holder) = scanned(&state);
                let held = state.segments().held();
                assert_eq!(
                    held.entries::<ByLayer>(),
                    by_layer,
                    "seed {seed}, rules {rules}, change {at}"
                );
                assert_eq!(
                    held.entries::<ByHolder>(),
                    by_holder,
                    "seed {seed}, rules {rules}, change {at}"
                );
            }
        }
    }
}

fn disk(name: &str) -> proto::StoredLayerName {
    proto::StoredLayerName {
        name: Some(proto::stored_layer_name::Name::Disk(String::from(name))),
    }
}

fn held(by: &str, layer: &str) -> Use {
    Use::Held(proto::segment::Held {
        by: String::from(by),
        layer: Some(disk(layer)),
        incarnation: 1,
        sequence: 1,
    })
}

/// A state with `layers` layers of four places each, every layer named by
/// a volume's chain, and as many free places again.
fn many(layers: u64) -> State {
    let volumes = (0..layers)
        .map(|n| proto::Volume {
            name: format!("v{n}"),
            chain: vec![proto::ChainLayer {
                layer: format!("d{n}"),
                ..Default::default()
            }],
            ..Default::default()
        })
        .collect();
    let places = (0..layers * 8).map(|n| proto::Segment {
        on: String::from("storage-1"),
        at: n << 26,
        r#use: Some(match n % 8 {
            0..=3 => held(if n % 2 == 0 { "w1" } else { "w2" }, &format!("d{}", n / 8)),
            _ => Use::Free(proto::segment::Free {}),
        }),
    });
    State::from_ordered(
        proto::State {
            rules: 4,
            volumes,
            ..Default::default()
        },
        places,
    )
}

#[test]
fn a_grant_and_a_layer_s_reads_cost_by_the_places_they_touch_not_by_the_pool() {
    for layers in [10, 1_000] {
        let mut state = many(layers);
        let free_at = 5 << 26;
        let granted = cost_of(|| state.hold("storage-1", free_at, &held("w1", "d0")));
        assert!(
            granted.fits(3, 0),
            "{layers} layers: a grant of a listed place: {granted:?}"
        );
        let new = cost_of(|| state.hold("storage-1", (layers * 8 + 1) << 26, &held("w1", "d0")));
        assert!(
            new.fits(3, 0),
            "{layers} layers: a grant of a new place: {new:?}"
        );
        let mut count = 0;
        let read = cost_of(|| count = state.segments().held_by("w1", &disk("d1")).count());
        assert_eq!(count, 2);
        assert!(
            read.fits(2, 0),
            "{layers} layers: one holder's places of a layer: {read:?}"
        );
        let sealed = cost_of(|| state.seal_layer(&disk("d2")));
        assert!(
            sealed.fits(8, 0),
            "{layers} layers: a layer sealed: {sealed:?}"
        );
        let freed = cost_of(|| state.free_layer(&disk("d3"), true));
        assert!(
            freed.fits(8, 0),
            "{layers} layers: a layer freed: {freed:?}"
        );
    }
}

#[test]
fn the_collection_reads_the_places_of_layers_nothing_refers_to_and_walks_only_the_layers() {
    let mut state = many(1_000);
    let quiet = cost_of(|| {
        super::collect(&mut state);
    });
    assert!(
        quiet.fits(0, 1),
        "with every layer referred to it reads no place and walks only the index of layers: {quiet:?}"
    );
    state.volumes.retain(|volume| volume.name != "v7");
    let mut collected = state.clone();
    let one = cost_of(|| {
        super::collect(&mut collected);
    });
    assert!(
        one.fits(8, 1),
        "a layer nothing refers to: its places read and freed, no other: {one:?}"
    );
    assert!(collected.segments().of_layer(&disk("d7")).next().is_none());
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below.max(1)
    }
}

/// What the pool's figures came to by walking every place, as before the
/// places were counted.
fn by_scan(state: &State, worker: &str) -> (Option<u64>, BTreeMap<String, (u64, u64)>, Vec<usize>) {
    let taken: Vec<(String, u64)> = state
        .segments()
        .iter()
        .filter(|place| matches!(place.r#use, Some(Use::Held(_) | Use::Sealed(_))))
        .map(|place| (place.on.clone(), place.at))
        .collect();
    let held = state.pools.get(worker).map(|pool| {
        taken
            .iter()
            .filter(|(on, at)| {
                pool.stretches
                    .iter()
                    .any(|stretch| stretch.pool == *on && (stretch.from..stretch.to).contains(at))
            })
            .count() as u64
    });
    let mut counts = BTreeMap::new();
    for place in state.segments().iter() {
        let counted: &mut (u64, u64) = counts.entry(place.on.clone()).or_default();
        match place.r#use {
            Some(Use::Held(_)) => counted.0 += 1,
            Some(Use::Sealed(_)) => counted.1 += 1,
            Some(Use::Free(_)) | None => {}
        }
    }
    let pieces = (0..8)
        .map(|piece| {
            taken
                .iter()
                .filter(|(on, at)| {
                    on == "storage-1" && (piece << 30..(piece + 1) << 30).contains(at)
                })
                .count()
        })
        .collect();
    (held, counts, pieces)
}

#[test]
fn the_pool_s_figures_are_what_walking_every_place_finds() {
    for seed in 1..=24_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let places = (0..dice.roll(400)).map(|_| proto::Segment {
            on: format!("storage-{}", dice.roll(2) + 1),
            at: (dice.roll(160) << 26) + if dice.roll(10) == 0 { 4096 } else { 0 },
            r#use: Some(match dice.roll(3) {
                0 => held(&format!("w{}", dice.roll(2)), "d0"),
                1 => Use::Sealed(proto::segment::Sealed {
                    layer: Some(disk("d1")),
                }),
                _ => Use::Free(proto::segment::Free {}),
            }),
        });
        let places: Vec<proto::Segment> = places.collect();
        let stretches = (0..dice.roll(4))
            .map(|_| {
                let from = dice.roll(160) << 26;
                proto::PoolStretch {
                    pool: format!("storage-{}", dice.roll(2) + 1),
                    from,
                    to: from + (dice.roll(60) << 26),
                }
            })
            .collect();
        let mut rest = proto::State::default();
        rest.pools.insert(
            String::from("w0"),
            proto::WorkerPool {
                stretches,
                segment: 64 << 20,
            },
        );
        let state = State::from_ordered(rest, places);
        let (held_scanned, counts_scanned, pieces_scanned) = by_scan(&state, "w0");
        let segment = super::super::segment_of(&state, &state.pools["w0"]);
        let total: u64 = state.pools["w0"]
            .stretches
            .iter()
            .map(|stretch| stretch.to.saturating_sub(stretch.from))
            .fold(0, u64::saturating_add);
        assert_eq!(
            super::super::pool_of(&state, "w0"),
            held_scanned.map(|held| (total, total.saturating_sub(held * segment))),
            "seed {seed}"
        );
        let counts: BTreeMap<String, (u64, u64)> = state
            .segments()
            .counts()
            .into_iter()
            .map(|(on, counted)| (String::from(on), (counted.held, counted.sealed)))
            .collect();
        assert_eq!(counts, counts_scanned, "seed {seed}");
        let pieces: Vec<usize> = (0..8)
            .map(|piece| {
                state
                    .segments()
                    .used_in("storage-1", piece << 30, (piece + 1) << 30)
            })
            .collect();
        assert_eq!(pieces, pieces_scanned, "seed {seed}");
    }
}

#[test]
fn the_pool_s_figures_read_the_places_they_count_and_walk_none() {
    let state = many(1_000);
    let mut rest = state.rest();
    rest.pools.insert(
        String::from("w1"),
        proto::WorkerPool {
            stretches: vec![proto::PoolStretch {
                pool: String::from("storage-1"),
                from: 0,
                to: 8 << 26,
            }],
            segment: 64 << 20,
        },
    );
    let state = State::from_ordered(rest, state.segments().iter().cloned());
    let free = cost_of(|| {
        assert!(super::super::pool_of(&state, "w1").is_some());
    });
    assert!(
        free.fits(4, 0),
        "a worker's free room reads the used places of its stretches: {free:?}"
    );
    let piece = cost_of(|| {
        assert_eq!(state.segments().used_in("storage-1", 8 << 26, 16 << 26), 4);
    });
    assert!(piece.fits(4, 0), "a piece's used places: {piece:?}");
    let counts = cost_of(|| {
        assert_eq!(state.segments().counts().len(), 1);
    });
    assert!(
        counts.fits(2, 1),
        "the volumes' counts walk the volumes, not the places: {counts:?}"
    );
}
