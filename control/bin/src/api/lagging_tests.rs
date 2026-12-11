use tonic::Status;
use virtax_cluster::proto::{self, Arriving, Placed};
use virtax_control_api::disk::CopyRequest;
use virtax_control_api::machine::MoveRequest;
use virtax_machine::proto::{BlockDevice, Device, Shape, device};

use super::lagging::Lagging;
use crate::failure;

fn named(status: &Status) -> Option<String> {
    failure::detail_name(status)
}

fn same(answered: &Status, before: &Status) {
    assert_eq!(answered.code(), before.code());
    assert_eq!(answered.message(), before.message());
    assert_eq!(answered.details(), before.details());
}

fn machine(arriving: bool) -> Placed {
    Placed {
        id: "mch_m".to_owned(),
        shape: Some(Shape {
            devices: vec![Device {
                kind: Some(device::Kind::Block(BlockDevice {
                    name: "root".to_owned(),
                    disk: "dsk_d".to_owned(),
                    mount_at: None,
                })),
            }],
            ..Default::default()
        }),
        on: Some("w1".to_owned()),
        arriving: arriving.then(|| Arriving {
            from: "w0".to_owned(),
        }),
        ..Default::default()
    }
}

fn under(rules: u32, machines: Vec<Placed>) -> virtax_cluster::state::State {
    crate::machines_held::with(
        proto::State {
            rules,
            ..Default::default()
        },
        machines,
    )
}

fn move_m() -> MoveRequest {
    MoveRequest {
        machine: "mch_m".to_owned(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_move_asked_of_a_follower_that_has_not_seen_the_machine_is_decided_by_the_cluster() {
    let follower = Lagging::new(under(4, vec![]), under(4, vec![machine(false)]));
    let answered = crate::machine::moved(&follower, move_m()).await;
    assert_ne!(
        answered.as_ref().err().and_then(named).as_deref(),
        Some("virtax.machine.NoSuchMachine"),
        "the cluster has the machine: {answered:?}"
    );
    let nowhere = Lagging::level(under(4, vec![]));
    let answered = crate::machine::moved(&nowhere, move_m())
        .await
        .expect_err("no such machine");
    same(&answered, &crate::machine::no_such_machine("mch_m"));
}

fn copy_d() -> CopyRequest {
    CopyRequest {
        disk: "dsk_d".to_owned(),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_copy_asked_of_a_follower_that_still_sees_its_disk_held_is_decided_by_the_cluster() {
    let follower = Lagging::new(
        under(4, vec![machine(true)]),
        under(4, vec![machine(false)]),
    );
    let answered = crate::disk::copied(&follower, copy_d()).await;
    assert_ne!(
        answered.as_ref().err().and_then(named).as_deref(),
        Some("virtax.machine.DiskNotLetGo"),
        "the cluster has let the disk go: {answered:?}"
    );
    let held = under(4, vec![machine(true)]);
    let before = failure::of_refusal(
        virtax_cluster::apply::copy_refused(&held.clone(), "dsk_d").expect("refused"),
    );
    let answered = crate::disk::copied(&Lagging::level(held), copy_d())
        .await
        .expect_err("not let go");
    same(&answered, &before);
    assert_eq!(
        named(&answered).as_deref(),
        Some("virtax.machine.DiskNotLetGo")
    );
}
