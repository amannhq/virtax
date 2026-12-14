use virtax_cluster::proto;
use virtax_cluster::state::{Disks, State};
use virtax_control_api::disk::ListRequest;
use virtax_machine::proto::{BlockDevice, Device, Disk, Shape, device};

use super::{got, listed, settled};

fn made(ids: &[&str]) -> State {
    let mut state = crate::machines_held::with(
        proto::State {
            rules: 5,
            ..Default::default()
        },
        vec![proto::Placed {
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
    );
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

#[test]
fn a_disk_is_got_and_waited_for_by_its_id_from_the_table() {
    let mut state = made(&["dsk_z", "dsk_m", "dsk_b"]);
    for id in ["dsk_z", "dsk_m", "dsk_b"] {
        assert_eq!(
            got(&state, id).ok().map(|disk| disk.id),
            Some(id.to_owned())
        );
    }
    assert_eq!(
        got(&state, "dsk_none").map_err(|status| status.code()),
        Err(tonic::Code::NotFound)
    );
    assert!(settled(&state, "dsk_m").is_none(), "still being made");
    state.update::<Disks, _>(&String::from("dsk_m"), |disk| disk.ready = true);
    state.update::<Disks, _>(&String::from("dsk_b"), |disk| {
        disk.failed = Some(String::from("gone"))
    });
    assert_eq!(
        settled(&state, "dsk_m").map(|ready| ready.ok().map(|disk| disk.id)),
        Some(Some(String::from("dsk_m")))
    );
    assert_eq!(
        settled(&state, "dsk_b").map(|failed| failed.ok().map(|disk| disk.failed)),
        Some(Some(Some(String::from("gone"))))
    );
    assert!(settled(&state, "dsk_z").is_none());
    assert_eq!(
        settled(&state, "dsk_none").map(|none| none.map_err(|status| status.code())),
        Some(Err(tonic::Code::NotFound))
    );
}

#[test]
fn from_rules_5_disks_are_listed_in_the_order_they_were_taken_in_not_by_id() {
    let mut state = made(&["dsk_z", "dsk_m", "dsk_af"]);
    for id in ["dsk_b", "dsk_a"] {
        let Ok(_) = state.put::<Disks>(Disk {
            id: id.to_owned(),
            ..Default::default()
        });
    }
    assert_eq!(
        ids(&listed(&state, &ListRequest::default())),
        ["dsk_z", "dsk_m", "dsk_af", "dsk_b", "dsk_a"]
    );
    state.delete::<Disks>(&String::from("dsk_z"));
    let Ok(_) = state.put::<Disks>(Disk {
        id: String::from("dsk_z"),
        ..Default::default()
    });
    assert_eq!(
        ids(&listed(&state, &ListRequest::default())),
        ["dsk_m", "dsk_af", "dsk_b", "dsk_a", "dsk_z"],
        "a disk made again goes last"
    );
}
