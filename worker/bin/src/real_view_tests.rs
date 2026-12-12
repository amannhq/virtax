//! A view followed by what the changes touched is the view made whole of
//! the same state, change after change.

use virtax_cluster::state::Touched;

use super::*;

fn fitted() -> Fitted {
    Fitted {
        kernel: PathBuf::from("/kernel"),
        command_line: String::new(),
        firmware: None,
        inside: None,
        kek: None,
    }
}

fn placed(id: &str, from: Option<&str>) -> cluster::Placed {
    cluster::Placed {
        id: id.into(),
        on: Some("worker-0".into()),
        from: from.map(String::from),
        ..Default::default()
    }
}

fn volume(name: &str, frozen: &[&str], live: &str) -> cluster::Volume {
    let link = |layer: &str, is: chain_layer::Is| ChainLayer {
        layer: layer.into(),
        is: is.into(),
    };
    cluster::Volume {
        name: name.into(),
        size: 64 << 20,
        chain: frozen
            .iter()
            .map(|layer| link(layer, chain_layer::Is::Frozen))
            .chain(std::iter::once(link(live, chain_layer::Is::Live)))
            .collect(),
        ..Default::default()
    }
}

fn held(on: &str, at: u64, by: &str, layer: &str) -> cluster::Segment {
    cluster::Segment {
        on: on.into(),
        at,
        r#use: Some(segment::Use::Held(segment::Held {
            by: by.into(),
            layer: Some(cluster::StoredLayerName {
                name: Some(stored_layer_name::Name::Disk(layer.into())),
            }),
            ..Default::default()
        })),
    }
}

/// One write to a copy of `state`, and what it touched.
fn written(state: &Agreed, write: impl FnOnce(&mut Agreed)) -> (Agreed, Touched) {
    let mut next = state.clone();
    write(&mut next);
    let touched = next.take_touched();
    (next, touched)
}

/// The follower's view of each state in turn, followed from the one before,
/// against the view made whole of it.
fn follows_as_made_whole(states: Vec<(Agreed, Touched)>) {
    let fitted = fitted();
    let finish = |_: &Agreed, _: &mut State, _: &BTreeMap<VolumeName, state::Making>| {};
    let mut states = states.into_iter();
    let (first, _) = states.next().expect("a first state");
    let mut follower = Follower::whole(
        Arc::new(first),
        virtax_cluster::lineage::Lineage::alone().version,
        &fitted,
        &finish,
    );
    for (at, (state, touched)) in states.enumerate() {
        let since = Since::of([Arc::new(touched)]);
        let version = virtax_cluster::lineage::Lineage::alone().version;
        let state = Arc::new(state);
        assert!(
            follower.follow(Arc::clone(&state), version, &since, &fitted, &finish),
            "change {at} is followed, not made whole"
        );
        let mut whole = from_cluster(&state, &fitted);
        whole.making.clear();
        assert_eq!(
            *follower.view(),
            whole,
            "the view followed through change {at} is the view made whole"
        );
    }
}

#[test]
fn a_view_followed_through_machines_volumes_and_their_places_is_the_view_made_whole() {
    let mut start = Agreed::default();
    for row in [volume("d-a", &["a-0"], "a-1"), volume("d-b", &[], "b-0")] {
        let Ok(_) = start.put::<virtax_cluster::state::Volumes>(row);
    }
    for row in [placed("m-1", None), placed("m-2", Some("m-1.p"))] {
        let Ok(_) = start.put::<virtax_cluster::state::Machines>(row);
    }
    start.list_places_anew([
        held("pool-1", 0, "worker-0", "a-1"),
        held("pool-1", 1, "worker-1", "a-2"),
        held("pool-1", 0, "worker-1", "b-0"),
    ]);
    let _ = start.take_touched();
    let mut states = vec![(start.clone(), Touched::default())];
    type Step<'a> = Box<dyn Fn(&mut Agreed) + 'a>;
    let steps: Vec<Step<'_>> = vec![
        Box::new(|state| {
            let Ok(_) = state.put::<virtax_cluster::state::Machines>(placed("m-3", None));
        }),
        Box::new(|state| {
            let Ok(_) =
                state.put::<virtax_cluster::state::Volumes>(volume("d-a", &["a-0", "a-1"], "a-2"));
        }),
        Box::new(|state| {
            let Ok(_) = state.put::<virtax_cluster::state::Volumes>(volume("d-c", &["b-0"], "c-0"));
        }),
        Box::new(|state| {
            let Ok(_) = state.put::<virtax_cluster::state::Machines>(placed("m-4", Some("m-1.p")));
        }),
        Box::new(|state| {
            state.delete::<virtax_cluster::state::Machines>(&String::from("m-2"));
        }),
        Box::new(|state| {
            state.delete::<virtax_cluster::state::Volumes>(&String::from("d-b"));
        }),
    ];
    let mut last = start;
    for step in steps {
        let (next, touched) = written(&last, |state| step(state));
        states.push((next.clone(), touched));
        last = next;
    }
    follows_as_made_whole(states);
}

#[test]
fn a_view_does_not_follow_a_kind_taken_in_whole() {
    let fitted = fitted();
    let finish = |_: &Agreed, _: &mut State, _: &BTreeMap<VolumeName, state::Making>| {};
    let state = Arc::new(Agreed::default());
    let mut follower = Follower::whole(
        Arc::clone(&state),
        virtax_cluster::lineage::Lineage::alone().version,
        &fitted,
        &finish,
    );
    let mut whole = Agreed::decode(&[]).expect("a state read in whole");
    let since = Since::of([Arc::new(whole.take_touched())]);
    assert!(
        !follower.follow(
            Arc::new(whole),
            virtax_cluster::lineage::Lineage::alone().version,
            &since,
            &fitted,
            &finish,
        ),
        "a state taken in whole is made whole"
    );
}

#[test]
fn from_the_fifth_rules_a_view_follows_the_volumes_of_a_layer_in_the_order_of_their_keys() {
    let mut start = Agreed::default();
    virtax_cluster::rules::fifth::raised(&mut start);
    let _ = start.take_touched();
    let mut states = vec![(start.clone(), Touched::default())];
    let (next, touched) = written(&start, |state| {
        let Ok(_) = state.put::<virtax_cluster::state::Volumes>(volume("d-b", &[], "x"));
    });
    states.push((next.clone(), touched));
    let (last, touched) = written(&next, |state| {
        let Ok(_) = state.put::<virtax_cluster::state::Volumes>(volume("d-a", &["x"], "y"));
    });
    states.push((last, touched));
    follows_as_made_whole(states);
}
