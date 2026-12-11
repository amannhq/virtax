//! Points and what was taken of them, held as tables: each write keeps the
//! place in blob order the list kept, and each write in place is made.

use super::*;
use crate::state::points::holding;

fn change(change: Change) -> proto::Change {
    proto::Change {
        change: Some(change),
    }
}

fn point(id: &str) -> model::Point {
    model::Point {
        id: String::from(id),
        of: String::from("mch_1"),
        ..Default::default()
    }
}

fn taken(point: &str, machine: &str, kept: bool) -> proto::PointTaken {
    proto::PointTaken {
        point: String::from(point),
        taken: Some(proto::Taken::default()),
        kept,
        machine: String::from(machine),
    }
}

fn point_ids(state: &State) -> Vec<String> {
    state
        .table::<Points>()
        .in_order()
        .map(|point| point.id.clone())
        .collect()
}

fn taken_points(state: &State) -> Vec<String> {
    state
        .table::<Taken>()
        .in_order()
        .map(|taken| taken.point.clone())
        .collect()
}

#[test]
fn an_updated_point_keeps_its_place() {
    let mut state = holding(
        proto::State::default(),
        [point("pnt_b"), point("pnt_a"), point("pnt_c")],
        [],
    );
    let outcome = apply_to(
        &mut state,
        change(Change::UpdatePoint(proto::UpdatePoint {
            point: String::from("pnt_b"),
            described: Some(model::Described {
                name: Some(String::from("before")),
                ..Default::default()
            }),
        })),
    );
    assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
    assert_eq!(point_ids(&state), ["pnt_b", "pnt_a", "pnt_c"]);
    assert_eq!(
        state
            .table::<Points>()
            .get(&String::from("pnt_b"))
            .map(|point| point.name.as_str()),
        Some("before")
    );
}

#[test]
fn a_taken_report_keeps_a_known_point_in_its_place_and_puts_a_new_one_last() {
    let mut machine = proto::Placed {
        id: String::from("mch_1"),
        ..Default::default()
    };
    machine.set_phase(Phase::Running);
    machine.set_wanted(Phase::Running);
    let mut state = holding(
        proto::State {
            rules: 4,
            machines: vec![machine],
            ..Default::default()
        },
        [point("pnt_a"), point("pnt_b"), point("pnt_c")],
        [taken("pnt_b", "", false), taken("pnt_a", "", false)],
    );
    let report = |point: &str, layer: &str| {
        change(Change::Reported(proto::Reported {
            reported: Some(Reported::Taken(proto::TakenHere {
                point: String::from(point),
                of: Some(proto::Taken {
                    memory: vec![proto::MemoryRegion {
                        layers: vec![String::from(layer)],
                        ..Default::default()
                    }],
                    disks: Vec::new(),
                }),
                machine: String::new(),
            })),
            ..Default::default()
        }))
    };
    for (point, layer) in [("pnt_b", "mem_b"), ("pnt_c", "mem_c")] {
        let outcome = apply_to(&mut state, report(point, layer));
        assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
    }
    assert_eq!(taken_points(&state), ["pnt_b", "pnt_a", "pnt_c"]);
    let memory = state
        .table::<Taken>()
        .get(&String::from("pnt_b"))
        .and_then(|taken| taken.taken.clone())
        .map(|made| made.memory[0].layers.clone());
    assert_eq!(memory, Some(vec![String::from("mem_b")]));
}

/// What a list retain by machine left, row for row: rows tied to no
/// machine, a point with no '.' among them, are never the machine's.
#[test]
fn what_is_taken_out_by_machine_is_what_the_list_retain_took_out() {
    let rows = [
        taken("pnt_plain", "", true),
        taken("mch_1.hibernate.1", "mch_1", false),
        taken("pnt_moved", "mch_1", true),
        taken("mch_2.move.1", "mch_2", false),
        taken("mch_1.move.2", "", false),
        taken("mch_1.hibernate.2", "mch_1", true),
    ];
    let mut listed: Vec<proto::PointTaken> = rows.to_vec();
    let mut state = holding(proto::State::default(), [], rows);
    let kept = |known: &proto::PointTaken| known.point == "mch_1.hibernate.2";
    listed.retain(|known| known.machine != "mch_1" || kept(known));
    drop_taken_of(&mut state, "mch_1", kept);
    let held: Vec<proto::PointTaken> = state.table::<Taken>().in_order().cloned().collect();
    assert_eq!(held, listed);
    drop_taken_tied(&mut state, "mch_2.move.1", "mch_1");
    assert_eq!(
        taken_points(&state).len(),
        4,
        "tied to another machine: kept"
    );
    drop_taken_tied(&mut state, "mch_1.move.2", "");
    assert_eq!(
        taken_points(&state),
        ["pnt_plain", "mch_2.move.1", "mch_1.hibernate.2"]
    );
}

#[test]
fn a_point_kept_marks_what_was_taken_of_it_kept_in_its_place() {
    let mut state = holding(
        proto::State::default(),
        [point("pnt_a"), point("pnt_b")],
        [taken("pnt_a", "", false), taken("pnt_b", "", false)],
    );
    let outcome = kept_sealed(&mut state, String::from("pnt_a"));
    assert!(matches!(outcome, Ok(_)), "{outcome:?}");
    assert_eq!(taken_points(&state), ["pnt_a", "pnt_b"]);
    let kept: Vec<bool> = state
        .table::<Taken>()
        .in_order()
        .map(|taken| taken.kept)
        .collect();
    assert_eq!(kept, [true, false]);
    assert!(
        state
            .table::<Points>()
            .get(&String::from("pnt_a"))
            .is_some_and(|point| point.ready),
        "kept, with nothing else to wait for: ready"
    );
}

#[test]
fn a_point_with_nothing_taken_is_ready_once_kept() {
    let mut state = holding(
        proto::State::default(),
        [point("pnt_a"), point("pnt_b")],
        [],
    );
    let outcome = kept_sealed(&mut state, String::from("pnt_b"));
    assert!(matches!(outcome, Ok(_)), "{outcome:?}");
    let ready: Vec<bool> = state
        .table::<Points>()
        .in_order()
        .map(|point| point.ready)
        .collect();
    assert_eq!(ready, [false, true]);
    assert_eq!(point_ids(&state), ["pnt_a", "pnt_b"]);
}

#[test]
fn a_point_whose_machine_is_gone_before_it_was_kept_fails_and_its_taken_goes() {
    let mut state = holding(
        proto::State::default(),
        [point("pnt_a"), point("pnt_b")],
        [taken("pnt_a", "", false), taken("pnt_b", "", true)],
    );
    fail_points(&mut state);
    let failed: Vec<bool> = state
        .table::<Points>()
        .in_order()
        .map(|point| point.failed.is_some())
        .collect();
    assert_eq!(failed, [true, false]);
    assert_eq!(point_ids(&state), ["pnt_a", "pnt_b"]);
    assert_eq!(taken_points(&state), ["pnt_b"]);
}

#[test]
fn a_disk_two_points_hold_names_the_first_in_blob_order_whatever_its_id() {
    let holding_disk = |id: &str| model::Point {
        disks: vec![model::PointDisk {
            name: String::from("root"),
            disk: String::from("dsk_1"),
        }],
        ..point(id)
    };
    let mut state = holding(
        proto::State {
            disks: vec![model::Disk {
                id: String::from("dsk_1"),
                ..Default::default()
            }],
            ..Default::default()
        },
        [holding_disk("pnt_b"), holding_disk("pnt_a")],
        [],
    );
    let Outcome::Refused(refusal) = apply_to(
        &mut state,
        change(Change::RemoveDisk(proto::RemoveDisk {
            disk: String::from("dsk_1"),
        })),
    ) else {
        panic!("a disk a point holds is not removed");
    };
    let held = model::DiskHeld::decode(refusal.detail.as_slice()).expect("its detail");
    assert_eq!(held.point, "pnt_b");
}
