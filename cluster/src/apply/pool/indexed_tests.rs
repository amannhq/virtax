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
