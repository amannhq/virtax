use super::super::{Outcome, apply};
use super::*;
use proto::change::Change;
use proto::reported::Reported;

fn change(change: Change) -> proto::Change {
    proto::Change {
        change: Some(change),
    }
}

fn report(by: &str, sequence: u64, reported: Reported) -> proto::Change {
    change(Change::Reported(proto::Reported {
        reported: Some(reported),
        by: String::from(by),
        incarnation: 1,
        sequence,
    }))
}

fn memory(name: &str) -> proto::StoredLayerName {
    proto::StoredLayerName {
        name: Some(Name::Memory(String::from(name))),
    }
}

fn point_state(point: &str) -> proto::StoredLayerName {
    proto::StoredLayerName {
        name: Some(Name::State(String::from(point))),
    }
}

fn disk(name: &str) -> proto::StoredLayerName {
    proto::StoredLayerName {
        name: Some(Name::Disk(String::from(name))),
    }
}

fn held(at: u64, by: &str, layer: proto::StoredLayerName) -> proto::Segment {
    proto::Segment {
        on: String::from("pool"),
        at,
        r#use: Some(Use::Held(proto::segment::Held {
            by: String::from(by),
            layer: Some(layer),
        })),
    }
}

/// Two workers; w1 holds places of a half-saved memory layer, of a half-saved
/// point's state, and of a volume's disk layer; w2 holds one of the same
/// memory layer.
fn state() -> proto::State {
    let mut state = proto::State::default();
    for (name, at) in [("w1", "10.0.0.1"), ("w2", "10.0.0.2")] {
        let joined = apply(
            &mut state,
            change(Change::Join(proto::JoinNode {
                name: String::from(name),
                at: String::from(at),
                kind: proto::NodeKind::Worker as i32,
            })),
        );
        assert!(matches!(joined, Outcome::Done(_)), "{joined:?}");
    }
    state.volumes.push(proto::Volume {
        name: String::from("v"),
        chain: vec![proto::ChainLayer {
            layer: String::from("d-live"),
            ..Default::default()
        }],
        ..Default::default()
    });
    state.segments = vec![
        held(1, "w1", memory("m-half")),
        held(2, "w1", memory("m-half")),
        held(3, "w1", point_state("p-half")),
        held(4, "w1", disk("d-live")),
        held(5, "w2", memory("m-half")),
    ];
    state
}

fn holders(state: &proto::State) -> Vec<u64> {
    state
        .segments
        .iter()
        .filter(|segment| matches!(segment.r#use, Some(Use::Held(_))))
        .map(|segment| segment.at)
        .collect()
}

fn local(state: &mut proto::State, kept: &[proto::StoredLayerName]) -> Outcome {
    apply(
        state,
        report(
            "w1",
            10,
            Reported::Local(proto::reported::Local {
                layers: kept.to_vec(),
            }),
        ),
    )
}

#[test]
fn a_memory_layer_s_place_is_given_back_by_the_worker_that_holds_it_and_only_by_it() {
    let mut state = state();
    let given = |by: &str, at: u64| {
        report(
            by,
            at,
            Reported::GivenBack(proto::reported::GivenBack {
                layer: Some(memory("m-half")),
                segments: vec![proto::SegmentAt {
                    on: String::from("pool"),
                    at,
                }],
                node: String::from(by),
            }),
        )
    };
    assert!(matches!(
        apply(&mut state, given("w1", 1)),
        Outcome::Done(_)
    ));
    assert!(matches!(
        apply(&mut state, given("w1", 5)),
        Outcome::Done(_)
    ));
    assert_eq!(
        holders(&state),
        [2, 3, 4, 5],
        "w2's place of the layer stays its own"
    );
}

#[test]
fn a_half_saved_layer_its_worker_no_longer_keeps_is_let_go_after_its_restart() {
    let mut state = state();
    assert!(matches!(local(&mut state, &[]), Outcome::Done(_)));
    assert_eq!(
        holders(&state),
        [4, 5],
        "w1's memory and state places go; its disk layer's and w2's stay"
    );
}

#[test]
fn a_layer_its_worker_still_keeps_stays_held() {
    let mut state = state();
    assert!(matches!(
        local(&mut state, &[memory("m-half"), point_state("p-half")]),
        Outcome::Done(_)
    ));
    assert_eq!(holders(&state), [1, 2, 3, 4, 5]);
}

#[test]
fn a_layer_a_taken_entry_a_region_or_a_point_names_is_never_let_go() {
    let mut taken = state();
    taken.taken.push(proto::PointTaken {
        point: String::from("p-other"),
        taken: Some(proto::Taken {
            memory: vec![proto::MemoryRegion {
                layers: vec![String::from("m-half")],
                ..Default::default()
            }],
            ..Default::default()
        }),
        kept: false,
        machine: String::new(),
    });
    let mut region = state();
    region.regions.push(proto::MachineRegion {
        machine: String::from("x"),
        layers: vec![String::from("m-half")],
        ..Default::default()
    });
    let mut point = state();
    point.points.push(virtax_machine::proto::Point {
        id: String::from("p-half"),
        ready: true,
        ..Default::default()
    });
    for (case, mut state, kept) in [
        ("a taken entry", taken, vec![1, 2, 4, 5]),
        ("a region", region, vec![1, 2, 4, 5]),
        ("a point", point, vec![3, 4, 5]),
    ] {
        assert!(matches!(local(&mut state, &[]), Outcome::Done(_)), "{case}");
        assert_eq!(holders(&state), kept, "{case}");
    }
}

#[test]
fn a_local_report_names_its_worker() {
    let mut state = state();
    let outcome = apply(
        &mut state,
        change(Change::Reported(proto::Reported {
            reported: Some(Reported::Local(proto::reported::Local {
                layers: Vec::new(),
            })),
            ..Default::default()
        })),
    );
    assert!(matches!(outcome, Outcome::Refused(_)), "{outcome:?}");
    assert_eq!(holders(&state), [1, 2, 3, 4, 5]);
}
