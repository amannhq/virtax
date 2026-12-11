use super::*;
use crate::state::{Rows, Wrote};

fn change(change: Change) -> proto::Change {
    proto::Change {
        change: Some(change),
    }
}

fn done(state: &mut State, one: Change) -> Noted {
    let noted = apply_noting(state, change(one));
    assert!(
        matches!(noted.outcome, Outcome::Done(_)),
        "{:?}",
        noted.outcome
    );
    noted
}

fn create(id: &str) -> Change {
    Change::CreateDisk(proto::CreateDisk {
        id: String::from(id),
        made: None,
        size: 1 << 30,
        described: None,
        live: format!("{id}-live"),
        base: format!("{id}-base"),
    })
}

fn three() -> State {
    let mut state = State::default();
    for id in ["dsk_c", "dsk_a", "dsk_b"] {
        done(&mut state, create(id));
    }
    state
}

fn listed(state: &State) -> Vec<String> {
    state
        .table::<Disks>()
        .in_order()
        .map(|disk| disk.id.clone())
        .collect()
}

#[test]
fn disks_are_kept_in_the_order_they_were_made_and_a_write_in_place_keeps_its_place() {
    let mut state = three();
    assert_eq!(listed(&state), ["dsk_c", "dsk_a", "dsk_b"]);
    done(
        &mut state,
        Change::GrowDisk(proto::GrowDisk {
            disk: String::from("dsk_c"),
            size: 2 << 30,
        }),
    );
    done(
        &mut state,
        Change::UpdateDisk(proto::UpdateDisk {
            disk: String::from("dsk_a"),
            described: Some(model::Described {
                name: Some(String::from("data")),
                ..Default::default()
            }),
        }),
    );
    assert_eq!(listed(&state), ["dsk_c", "dsk_a", "dsk_b"]);
    assert_eq!(disk_at(&state, "dsk_c").map(|disk| disk.size), Ok(2 << 30));
    assert_eq!(
        disk_at(&state, "dsk_a").map(|disk| disk.name.clone()),
        Ok(String::from("data"))
    );
    done(
        &mut state,
        Change::RemoveDisk(proto::RemoveDisk {
            disk: String::from("dsk_a"),
        }),
    );
    done(&mut state, create("dsk_a"));
    assert_eq!(
        listed(&state),
        ["dsk_c", "dsk_b", "dsk_a"],
        "a disk made again under a removed one's id goes last"
    );
}

#[test]
fn a_change_of_a_disk_touches_its_row_and_no_other() {
    let mut state = three();
    let before = disk_at(&state, "dsk_a").cloned().expect("the disk");
    let noted = done(
        &mut state,
        Change::GrowDisk(proto::GrowDisk {
            disk: String::from("dsk_a"),
            size: 2 << 30,
        }),
    );
    let after = disk_at(&state, "dsk_a").cloned().expect("the disk");
    assert_eq!(noted.touched.kinds().collect::<Vec<_>>(), ["disks"]);
    let Some(Rows::Changed(changed)) = noted.touched.of::<Disks>() else {
        panic!("the disk's row is touched: {:?}", noted.touched);
    };
    assert_eq!(changed.len(), 1, "{changed:?}");
    let wrote = changed.get(&String::from("dsk_a")).expect("its row");
    let Wrote {
        before: Some(was),
        after: Some(now),
    } = wrote
    else {
        panic!("written in place: {wrote:?}");
    };
    assert_eq!((was.row.clone(), now.row.clone()), (before, after));
    assert_eq!(was.at, now.at, "in place");

    let noted = done(
        &mut state,
        Change::RemoveDisk(proto::RemoveDisk {
            disk: String::from("dsk_b"),
        }),
    );
    let Some(Rows::Changed(changed)) = noted.touched.of::<Disks>() else {
        panic!("the removed disk's row is touched");
    };
    assert_eq!(changed.keys().collect::<Vec<_>>(), [&String::from("dsk_b")]);
    assert!(changed[&String::from("dsk_b")].after.is_none());

    let noted = done(
        &mut state,
        Change::LeaderElected(proto::LeaderElected {
            node: String::from("ctl-0"),
        }),
    );
    assert!(
        noted.touched.of::<Disks>().is_none(),
        "a change that leaves every disk as it was touches none"
    );
}

#[test]
fn a_disk_frozen_for_a_point_goes_with_the_point() {
    let mut state = three();
    let frozen = disk_at(&state, "dsk_b").cloned().expect("the disk");
    let point = model::Point {
        id: String::from("pnt_1"),
        disks: vec![model::PointDisk {
            name: String::from("boot"),
            disk: String::from("dsk_b"),
        }],
        ..Default::default()
    };
    state.points.push(point);
    let noted = done(
        &mut state,
        Change::RemovePoint(proto::RemovePoint {
            point: String::from("pnt_1"),
        }),
    );
    assert_eq!(listed(&state), ["dsk_c", "dsk_a"]);
    let Some(Rows::Changed(changed)) = noted.touched.of::<Disks>() else {
        panic!("the frozen disk's row is touched");
    };
    assert_eq!(
        changed[&String::from("dsk_b")]
            .before
            .as_ref()
            .map(|was| &was.row),
        Some(&frozen)
    );
}

#[test]
fn a_point_made_ready_makes_its_disks_ready_even_one_said_failed() {
    let mut state = State::from(proto::State {
        volumes: vec![proto::Volume {
            name: String::from("dsk_p"),
            size: 1 << 30,
            chain: vec![chain_layer("l0", Is::Frozen)],
            ..Default::default()
        }],
        layers: vec![proto::StoredLayer {
            layer: Some(disk_layer("l0")),
            whole: true,
            here: Vec::new(),
        }],
        points: vec![model::Point {
            id: String::from("pnt_1"),
            disks: vec![model::PointDisk {
                name: String::from("boot"),
                disk: String::from("dsk_p"),
            }],
            ..Default::default()
        }],
        taken: vec![proto::PointTaken {
            point: String::from("pnt_1"),
            taken: None,
            kept: true,
            machine: String::from("mch_1"),
        }],
        ..Default::default()
    });
    put_disk(
        &mut state,
        model::Disk {
            id: String::from("dsk_p"),
            failed: Some(String::from("the image's layer cannot be read")),
            ..Default::default()
        },
    );
    put_disk(
        &mut state,
        model::Disk {
            id: String::from("dsk_q"),
            ..Default::default()
        },
    );
    settle_copies(&mut state);
    assert!(
        !disk_at(&state, "dsk_p").expect("the disk").ready,
        "the settle of copies leaves a failed disk"
    );
    settle_points(&mut state);
    assert!(state.points[0].ready);
    assert!(
        disk_at(&state, "dsk_p").expect("the disk").ready,
        "the point's settle writes its disk ready"
    );
    let order: Vec<&str> = state
        .table::<Disks>()
        .in_order()
        .map(|disk| disk.id.as_str())
        .collect();
    assert_eq!(
        order,
        ["dsk_p", "dsk_q"],
        "a disk the point's settle makes ready keeps its place"
    );
}

fn reported(what: proto::reported::Reported) -> Change {
    Change::Reported(proto::Reported {
        reported: Some(what),
        ..Default::default()
    })
}

#[test]
fn every_write_of_a_disk_in_place_keeps_its_place() {
    use proto::reported::Reported as R;
    let mut state = three();
    let placed = |state: &State| -> Vec<(String, bool, Option<String>, Option<String>)> {
        state
            .table::<Disks>()
            .in_order()
            .map(|disk| {
                (
                    disk.id.clone(),
                    disk.ready,
                    disk.waiting.clone(),
                    disk.failed.clone(),
                )
            })
            .collect()
    };
    done(
        &mut state,
        reported(R::DiskWaiting(proto::reported::DiskWaiting {
            disk: String::from("dsk_c"),
            why: Some(String::from("the pool is full")),
        })),
    );
    done(
        &mut state,
        reported(R::DiskWaiting(proto::reported::DiskWaiting {
            disk: String::from("dsk_a"),
            why: Some(String::from("the pool is full")),
        })),
    );
    let waiting = Some(String::from("the pool is full"));
    assert_eq!(
        placed(&state),
        [
            (String::from("dsk_c"), false, waiting.clone(), None),
            (String::from("dsk_a"), false, waiting.clone(), None),
            (String::from("dsk_b"), false, None, None),
        ]
    );
    done(
        &mut state,
        reported(R::Ready(proto::ReadyDisk {
            disk: String::from("dsk_c"),
            size: 2 << 30,
            says: None,
        })),
    );
    done(
        &mut state,
        reported(R::Failed(proto::reported::Failed {
            failed: String::from("dsk_a"),
            why: String::from("the registry went away"),
        })),
    );
    assert_eq!(
        placed(&state),
        [
            (String::from("dsk_c"), true, None, None),
            (
                String::from("dsk_a"),
                false,
                waiting,
                Some(String::from("the registry went away"))
            ),
            (String::from("dsk_b"), false, None, None),
        ],
        "made ready (its reason to wait forgotten) and failed, each where it was"
    );
}
