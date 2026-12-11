use virtax_machine::proto::Disk;

use super::disks_by_state;
use crate::state::{Disks, State};

#[test]
fn the_disks_gauge_counts_the_table_s_disks_by_state() {
    let mut state = State::default();
    let disk = |id: &str, ready: bool, frozen: bool, failed: bool| Disk {
        id: id.to_owned(),
        ready,
        frozen,
        failed: failed.then(|| String::from("gone")),
        ..Default::default()
    };
    for row in [
        disk("dsk_z", false, false, false),
        disk("dsk_y", true, false, false),
        disk("dsk_x", true, false, false),
        disk("dsk_w", true, true, false),
        disk("dsk_v", true, true, true),
        disk("dsk_u", false, false, false),
        disk("dsk_t", true, false, false),
    ] {
        let Ok(_) = state.put::<Disks>(row);
    }
    assert_eq!(
        disks_by_state(&state),
        [("making", 2), ("ready", 3), ("failed", 1), ("frozen", 1)]
    );
    assert_eq!(
        disks_by_state(&State::default()),
        [("making", 0), ("ready", 0), ("failed", 0), ("frozen", 0)]
    );
}

#[test]
fn the_disks_gauge_reads_four_counts_and_walks_no_disk() {
    let mut state = State::default();
    for n in 0..1_000u32 {
        let Ok(_) = state.put::<Disks>(Disk {
            id: format!("dsk_{n:04}"),
            ready: !n.is_multiple_of(3),
            frozen: n.is_multiple_of(7),
            failed: n.is_multiple_of(11).then(|| String::from("gone")),
            ..Default::default()
        });
    }
    let mut counts = [("", 0); 4];
    let cost = crate::state::cost_of(|| counts = disks_by_state(&state));
    assert!(cost.fits(4, 0), "{cost:?}");
    assert_eq!(counts.iter().map(|(_, count)| count).sum::<u64>(), 1_000);
}
