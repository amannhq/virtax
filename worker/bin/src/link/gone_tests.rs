use super::*;
use crate::cluster::Local;
use crate::state::{Layer, LayerIs, Placed, State};

fn told(told: wire::told::Told) -> wire::talk_answer::Said {
    wire::talk_answer::Said::Told(wire::Told { told: Some(told) })
}

fn places(at: &[u64]) -> Option<wire::Places> {
    Some(wire::Places {
        places: at
            .iter()
            .map(|at| wire::Segment {
                on: "storage-1".into(),
                at: *at,
                r#use: None,
            })
            .collect(),
    })
}

fn whole(layer: &str, at: &[u64]) -> wire::talk_answer::Said {
    told(wire::told::Told::Whole(wire::TellWhole {
        layer: Some(wire::AnyLayer {
            kind: Some(wire::any_layer::Kind::Disk(layer.into())),
        }),
        of: places(at),
    }))
}

fn kept(point: &str, at: &[u64]) -> wire::talk_answer::Said {
    told(wire::told::Told::Kept(wire::TellKept {
        point: point.into(),
        of: places(at),
    }))
}

fn cluster(directory: &tempfile::TempDir) -> Local {
    Local::open(
        "worker-0".into(),
        directory.path().join("record.json"),
        || State::new(64 << 20, Vec::new()),
    )
    .unwrap()
}

/// A storage server tells again, on every link, each layer it made whole and
/// each point's state it kept, until it forgets them. Of a layer or a point
/// the cluster has no record of any more, as one removed since, nothing is
/// reported, which the cluster would only refuse; the storage server is
/// ordered to forget it instead, so that it is told no more.
#[tokio::test]
async fn a_whole_or_a_kept_of_what_the_cluster_has_no_record_of_is_forgotten_not_reported() {
    let directory = tempfile::tempdir().unwrap();
    let heard = Arc::new(Hearing::default());
    let cluster = cluster(&directory);
    hear(&cluster, &heard, whole("lyr_removed", &[0, 4096])).await;
    hear(&cluster, &heard, kept("pnt_removed", &[8192])).await;
    assert_eq!(
        cluster.registered(),
        Vec::<Change>::new(),
        "nothing is reported"
    );
    assert_eq!(
        heard.take_forgets(),
        vec![
            AnyLayer::Disk(LayerName::from("lyr_removed")),
            AnyLayer::State(PointId::from("pnt_removed")),
        ],
        "the storage server is ordered to forget both"
    );
    assert_eq!(heard.take_forgets(), Vec::<AnyLayer>::new(), "once");
}

/// What could be a report not applied here yet is reported as before, and
/// nothing of it is forgotten: a whole is told again until the cluster has
/// it. So is one heard while this worker does not follow the cluster (its
/// view behind, or held up), one of a thing its view has a record of, one
/// that names a place the view holds for anything, and one that names no
/// places.
#[tokio::test]
async fn a_whole_or_a_kept_that_may_not_be_applied_yet_is_still_reported() {
    let directory = tempfile::tempdir().unwrap();
    let heard = Arc::new(Hearing::default());
    let cluster = cluster(&directory);
    cluster.hold(Some("behind"));
    hear(&cluster, &heard, whole("lyr_behind", &[0])).await;
    hear(&cluster, &heard, kept("pnt_behind", &[4096])).await;
    cluster.hold(None);
    cluster
        .change(|state| {
            state.layers.insert(
                LayerName::from("lyr_granted"),
                Layer {
                    is: LayerIs::Frozen { whole: false },
                    segments: vec![Placed {
                        on: "storage-1".into(),
                        at: 65536,
                        by: "worker-0".into(),
                    }],
                },
            );
            state.occupied.insert(("storage-1".into(), 131072));
        })
        .unwrap();
    hear(&cluster, &heard, whole("lyr_granted", &[65536])).await;
    hear(&cluster, &heard, whole("lyr_on_a_held_place", &[131072])).await;
    hear(&cluster, &heard, kept("pnt_on_a_held_place", &[131072])).await;
    hear(
        &cluster,
        &heard,
        told(wire::told::Told::Kept(wire::TellKept {
            point: "pnt_unnamed".into(),
            of: None,
        })),
    )
    .await;
    let reported: Vec<String> = cluster
        .registered()
        .into_iter()
        .map(|change| match change {
            Change::Whole { layer, .. } => layer.to_string(),
            Change::Kept { point, .. } => point.to_string(),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        reported,
        [
            AnyLayer::Disk(LayerName::from("lyr_behind")).to_string(),
            String::from("pnt_behind"),
            AnyLayer::Disk(LayerName::from("lyr_granted")).to_string(),
            AnyLayer::Disk(LayerName::from("lyr_on_a_held_place")).to_string(),
            String::from("pnt_on_a_held_place"),
            String::from("pnt_unnamed"),
        ],
        "each is reported"
    );
    assert_eq!(
        heard.take_forgets(),
        Vec::<AnyLayer>::new(),
        "nothing is forgotten"
    );
}
