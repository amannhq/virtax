use virtax_cluster::proto::{self, Placed};
use virtax_machine::proto::{BlockDevice, Device, Shape, device};

use super::in_use;

fn with_disk(id: &str, disk: &str) -> Placed {
    Placed {
        id: id.to_owned(),
        shape: Some(Shape {
            devices: vec![Device {
                kind: Some(device::Kind::Block(BlockDevice {
                    name: "root".to_owned(),
                    disk: disk.to_owned(),
                    mount_at: None,
                })),
            }],
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn a_disk_is_in_use_while_a_machine_has_it_as_a_block() {
    let state = crate::machines_held::with(
        proto::State::default(),
        [with_disk("mch_z", "dsk_1"), with_disk("mch_a", "dsk_3")],
    );
    assert!(in_use(&state, "dsk_1"));
    assert!(in_use(&state, "dsk_3"));
    assert!(!in_use(&state, "dsk_2"), "a disk no machine has");
}
