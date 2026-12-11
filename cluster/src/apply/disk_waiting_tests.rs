use super::*;

fn apply(state: &mut State, change: proto::Change) -> Outcome {
    apply_to(state, change)
}

fn waiting(state: &mut State, why: Option<&str>) -> Outcome {
    apply(
        state,
        proto::Change {
            change: Some(Change::Reported(proto::Reported {
                reported: Some(Reported::DiskWaiting(proto::reported::DiskWaiting {
                    disk: String::from("dsk_1"),
                    why: why.map(String::from),
                })),
                ..Default::default()
            })),
        },
    )
}

fn first(state: &State) -> &model::Disk {
    disk_at(state, "dsk_1").unwrap()
}

fn ready(state: &mut State, ready: bool) {
    let mut disk = first(state).clone();
    disk.ready = ready;
    put_disk(state, disk);
}

#[test]
fn a_disk_says_why_it_waits_until_the_reason_is_taken_away_or_it_is_ready() {
    let mut state = State::default();
    put_disk(
        &mut state,
        model::Disk {
            id: String::from("dsk_1"),
            ..Default::default()
        },
    );
    waiting(
        &mut state,
        Some("the pool has no room for its image's layer"),
    );
    assert_eq!(
        first(&state).waiting.as_deref(),
        Some("the pool has no room for its image's layer")
    );
    waiting(&mut state, None);
    assert_eq!(first(&state).waiting, None);
    waiting(&mut state, Some("fetching its image from docker.io"));
    ready(&mut state, true);
    waiting(&mut state, Some("late"));
    assert_eq!(
        first(&state).waiting,
        None,
        "a ready disk waits for nothing"
    );
    ready(&mut state, false);
    waiting(&mut state, Some("fetching its image from docker.io"));
    ready(&mut state, true);
    let noted = apply(
        &mut state,
        proto::Change {
            change: Some(Change::LeaderElected(Default::default())),
        },
    );
    assert!(matches!(noted, Outcome::Done(_)));
    assert_eq!(
        first(&state).waiting,
        None,
        "the reason goes once the disk is ready"
    );
    assert!(matches!(
        apply(
            &mut state,
            proto::Change {
                change: Some(Change::Reported(proto::Reported {
                    reported: Some(Reported::DiskWaiting(proto::reported::DiskWaiting {
                        disk: String::from("dsk_none"),
                        why: Some(String::from("x")),
                    })),
                    ..Default::default()
                })),
            },
        ),
        Outcome::Refused(_)
    ));
}
