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
