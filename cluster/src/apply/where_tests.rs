use super::*;

/// Two disks of one machine, listed in the order other than their names':
/// d-b first, held by w2 and open nowhere; then d-a, held and open on w1.
fn two_holders() -> State {
    let volume = |name: &str, open: Option<&str>, held: &str| proto::Volume {
        name: String::from(name),
        open: open.map(String::from),
        held: Some(String::from(held)),
        ..Default::default()
    };
    state_of(
        proto::State::default(),
        vec![volume("d-b", None, "w2"), volume("d-a", Some("w1"), "w1")],
        Vec::new(),
    )
}

#[test]
fn the_first_of_a_machine_s_volumes_as_the_state_lists_them_decides_who_holds_them() {
    let state = two_holders();
    for disks in [["d-a", "d-b"], ["d-b", "d-a"]] {
        assert_eq!(
            place::where_held(&state, disks),
            Some((String::from("d-b"), String::from("w2"))),
            "the volume listed first, not the first by name nor the first asked"
        );
        assert_eq!(place::where_open(&state, disks), Some(String::from("w1")));
    }
    let disks = [String::from("d-a"), String::from("d-b")];
    assert_eq!(
        place::to_start(&state, "", place::Need::default(), &disks),
        Ok(place::Placing::Waits(String::from(
            "it waits for its disk d-b to be let go by w2"
        )))
    );
}

#[test]
fn listed_the_other_way_the_other_volume_decides() {
    let mut state = two_holders();
    let first = volume(&state, "d-b").cloned().expect("d-b");
    state.delete::<Volumes>(&first.name);
    let Ok(_) = state.put::<Volumes>(first);
    assert_eq!(
        place::where_held(&state, ["d-a", "d-b"]),
        Some((String::from("d-a"), String::from("w1")))
    );
}

#[test]
fn a_volume_written_in_place_keeps_its_place_and_says_only_what_it_touched() {
    let mut state = two_holders();
    let noted = apply_noting(
        &mut state,
        proto::Change {
            change: Some(Change::Reported(proto::Reported {
                by: String::from("w2"),
                reported: Some(Reported::Dropped(proto::reported::Dropped {
                    node: String::from("w2"),
                    volumes: vec![String::from("d-b")],
                })),
                ..Default::default()
            })),
        },
    );
    assert!(matches!(noted.outcome, Outcome::Done(_)), "{:?}", noted.outcome);
    assert_eq!(
        listed_volumes(&state)
            .into_iter()
            .map(|volume| (volume.name.as_str(), volume.held.as_deref()))
            .collect::<Vec<_>>(),
        [("d-b", None), ("d-a", Some("w1"))]
    );
    let Some(crate::state::Rows::Changed(changed)) = noted.touched.of::<Volumes>() else {
        panic!("the volumes were written: {:?}", noted.touched);
    };
    assert_eq!(changed.keys().collect::<Vec<_>>(), [&String::from("d-b")]);
    let wrote = &changed[&String::from("d-b")];
    assert_eq!(
        wrote.before.as_ref().map(|placed| placed.at),
        wrote.after.as_ref().map(|placed| placed.at),
        "written in place"
    );
    assert_eq!(noted.touched.of::<Layers>(), None);
}
