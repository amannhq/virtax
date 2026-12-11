//! What the pool's reads and writes cost, counted.

use crate::proto;
use crate::proto::segment::Use;
use crate::state::{State, cost_of};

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
    crate::apply::state_of(
        State::from_ordered(
            proto::State {
                rules: 4,
                ..Default::default()
            },
            places,
        ),
        volumes,
        Vec::new(),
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

/// What the collection of the places reads, once the images are settled:
/// the images' own steps read the images and are held to their cost by
/// their own tests.
fn places_collected(state: &mut State) -> crate::state::Cost {
    let carried = super::hidden_points(state);
    let cost = cost_of(|| {
        crate::apply::images::settle(state);
        crate::apply::images::forget_unmade(state);
        super::collect_agreed(state, (0, 0, 0, 0, 0), &carried);
    });
    let _ = state.take_touched();
    cost
}

#[test]
fn the_collection_reads_the_places_of_layers_nothing_refers_to_and_walks_only_the_layers() {
    let mut costs = Vec::new();
    for layers in [10, 1_000] {
        let mut state = many(layers);
        let quiet = places_collected(&mut state);
        assert!(
            quiet.fits(0, 0),
            "{layers} layers, every one referred to and nothing written: the whole pass reads nothing and walks nothing: {quiet:?}"
        );
        state.delete::<crate::state::Volumes>(&String::from("v7"));
        let one = places_collected(&mut state);
        assert!(
            one.fits(4 * 4 + 8, 0),
            "{layers} layers, one nothing refers to: the whole pass reads that layer's count, its four places, their holders and its stored layer, and walks nothing: {one:?}"
        );
        assert!(state.segments().on_layer(&disk("d7")).next().is_none());
        costs.push(one);
    }
    assert_eq!(
        costs[0], costs[1],
        "the cost of one layer is the same however many layers there are"
    );
}
