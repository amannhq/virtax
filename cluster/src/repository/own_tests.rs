//! A node's own report that a layer is whole, naming its places, still on
//! its way: the node's merged views have the layer's places as the agreed
//! change will, its named places sealed and the node's other places held for
//! the layer free, and nothing is sealed the way of the rules before.

use std::sync::Arc;

use super::*;
use crate::proto::{self, segment::Use};
use crate::raft::Shared;

fn layer() -> proto::StoredLayerName {
    proto::StoredLayerName {
        name: Some(proto::stored_layer_name::Name::Disk(String::from("l0"))),
    }
}

fn held(at: u64) -> proto::Segment {
    proto::Segment {
        on: String::from("pool"),
        at,
        r#use: Some(Use::Held(proto::segment::Held {
            by: String::from("w1"),
            layer: Some(layer()),
            ..Default::default()
        })),
    }
}

/// Disk d1, open on w1, whose frozen layer l0 has places 1 and 2 held by w1:
/// 1 written, 2 granted and never written.
fn agreed() -> State {
    State {
        rules: 4,
        volumes: vec![proto::Volume {
            name: String::from("d1"),
            size: 1 << 30,
            chain: vec![
                proto::ChainLayer {
                    layer: String::from("l0"),
                    is: proto::chain_layer::Is::Frozen as i32,
                },
                proto::ChainLayer {
                    layer: String::from("l1"),
                    is: proto::chain_layer::Is::Live as i32,
                },
            ],
            open: Some(String::from("w1")),
            held: Some(String::from("w1")),
            left: None,
        }],
        layers: vec![proto::StoredLayer {
            layer: Some(layer()),
            ..Default::default()
        }],
        segments: vec![held(1), held(2)],
        ..Default::default()
    }
}

/// The report as w1 registers it, with no reporter: control names it.
fn whole(by: &str, incarnation: u64, sequence: u64) -> Change {
    Change {
        change: Some(proto::change::Change::Reported(proto::Reported {
            reported: Some(proto::reported::Reported::Whole(layer())),
            by: String::from(by),
            incarnation,
            sequence,
            made_of: Some(proto::Places {
                places: vec![proto::SegmentAt {
                    on: String::from("pool"),
                    at: 1,
                }],
            }),
        })),
    }
}

fn uses(state: &State) -> Vec<(u64, Option<Use>)> {
    state
        .segments
        .iter()
        .map(|segment| (segment.at, segment.r#use.clone()))
        .collect()
}

#[test]
fn a_pending_whole_naming_its_places_is_in_the_merged_views_as_the_agreed_change_will_be() {
    let mut expected = agreed();
    let applied = apply::apply(&mut expected, whole("w1", 1, 1));
    assert!(matches!(applied, apply::Outcome::Done(_)), "{applied:?}");
    let repository = Repository::new(Some(Arc::new(Shared::holding(agreed()))), "w1");
    repository.register(whole("", 0, 0));
    let sealed = Some(Use::Sealed(proto::segment::Sealed {
        layer: Some(layer()),
    }));
    let free = Some(Use::Free(proto::segment::Free {}));
    for (view, state) in [
        ("merged", repository.merged()),
        ("light", repository.merged_light()),
    ] {
        assert_eq!(
            uses(&state),
            [(1, sealed.clone()), (2, free.clone())],
            "the {view} view seals the named place and frees the unwritten one, as the agreed change does"
        );
        assert_eq!(uses(&state), uses(&expected), "{view}");
    }
}
