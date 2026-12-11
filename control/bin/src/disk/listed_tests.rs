use virtax_cluster::proto;
use virtax_cluster::state::{Disks, State};
use virtax_control_api::disk::ListRequest;
use virtax_machine::proto::{BlockDevice, Device, Disk, Shape, device};

use super::listed;

fn made(ids: &[&str]) -> State {
    let mut state = State::from(proto::State {
        machines: vec![proto::Placed {
            id: String::from("mch_1"),
            shape: Some(Shape {
                devices: vec![Device {
                    kind: Some(device::Kind::Block(BlockDevice {
                        name: String::from("boot"),
                        disk: String::from("dsk_m"),
                        mount_at: None,
                    })),
                }],
                ..Default::default()
            }),
            ..Default::default()
        }],
        ..Default::default()
    });
    for id in ids {
        let Ok(_) = state.put::<Disks>(Disk {
            id: (*id).to_owned(),
            frozen: id.ends_with('f'),
            ..Default::default()
        });
    }
    state
}

fn ids(disks: &[Disk]) -> Vec<&str> {
    disks.iter().map(|disk| disk.id.as_str()).collect()
}

#[test]
fn disks_are_listed_in_the_order_they_were_made_not_by_id() {
    let state = made(&["dsk_z", "dsk_m", "dsk_af", "dsk_b"]);
    assert_eq!(
        ids(&listed(&state, &ListRequest::default())),
        ["dsk_z", "dsk_m", "dsk_af", "dsk_b"]
    );
    let unused = ListRequest {
        unused: Some(true),
        ..Default::default()
    };
    assert_eq!(ids(&listed(&state, &unused)), ["dsk_z", "dsk_af", "dsk_b"]);
    let frozen = ListRequest {
        frozen: Some(false),
        ..Default::default()
    };
    assert_eq!(ids(&listed(&state, &frozen)), ["dsk_z", "dsk_m", "dsk_b"]);
}

#[test]
fn a_disk_written_again_keeps_its_place_and_one_made_again_goes_last() {
    let mut state = made(&["dsk_z", "dsk_m", "dsk_b"]);
    let Ok(_) = state.put::<Disks>(Disk {
        id: String::from("dsk_z"),
        size: 2,
        ..Default::default()
    });
    state.delete::<Disks>(&String::from("dsk_m"));
    let Ok(_) = state.put::<Disks>(Disk {
        id: String::from("dsk_m"),
        ..Default::default()
    });
    assert_eq!(
        ids(&listed(&state, &ListRequest::default())),
        ["dsk_z", "dsk_b", "dsk_m"]
    );
}
