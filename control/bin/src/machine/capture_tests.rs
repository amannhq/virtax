use std::time::Duration;

use virtax_cluster::proto::{self, Placed};
use virtax_cluster::state::State;
use virtax_control_api::machine::CaptureRequest;
use virtax_machine::proto::{BlockDevice, Device, Phase, Shape, device};

use super::captured;
use crate::api::lagging::Lagging;
use crate::failure;

fn block(name: &str) -> Device {
    Device {
        kind: Some(device::Kind::Block(BlockDevice {
            name: name.to_owned(),
            disk: format!("dsk_{name}"),
            mount_at: None,
        })),
    }
}

fn running(blocks: &[&str]) -> State {
    crate::machines_held::with(
        proto::State {
            rules: 5,
            ..Default::default()
        },
        vec![Placed {
            id: "mch_m".to_owned(),
            shape: Some(Shape {
                devices: blocks.iter().map(|name| block(name)).collect(),
                ..Default::default()
            }),
            on: Some("w1".to_owned()),
            phase: Phase::Running as i32,
            wanted: Phase::Running as i32,
            ..Default::default()
        }],
    )
}

fn capture() -> CaptureRequest {
    CaptureRequest {
        machine: "mch_m".to_owned(),
        ..Default::default()
    }
}

fn plugged(state: &mut State, name: &str) {
    crate::machines_held::change(state, 0, |machine| {
        if let Some(shape) = machine.shape.as_mut() {
            shape.devices.push(block(name));
        }
    });
}

fn unplugged(state: &mut State, name: &str) {
    crate::machines_held::change(state, 0, |machine| {
        if let Some(shape) = machine.shape.as_mut() {
            shape.devices.retain(|device| {
                !matches!(&device.kind, Some(device::Kind::Block(block)) if block.name == name)
            });
        }
    });
}

fn points(follower: &Lagging) -> usize {
    follower
        .leader
        .lock()
        .expect("leader")
        .table::<virtax_cluster::state::Points>()
        .len()
}

#[tokio::test]
async fn a_machine_is_captured_as_apply_takes_it_when_nothing_crosses() {
    let follower = Lagging::level(running(&["root"]));
    let point = captured(&follower, capture()).await.expect("captured");
    assert_eq!(point.disks.len(), 1);
    assert_eq!(points(&follower), 1);
}

#[tokio::test]
async fn a_plug_agreed_just_before_the_capture_is_captured_with_the_rest() {
    let follower = Lagging::level(running(&["root"]));
    let mut once = true;
    *follower.crossing.lock().expect("crossing") = Box::new(move |leader| {
        if std::mem::take(&mut once) {
            plugged(leader, "data");
        }
    });
    let point = captured(&follower, capture())
        .await
        .map_err(|status| status.message().to_owned());
    let names: Option<Vec<String>> = point
        .as_ref()
        .ok()
        .map(|point| point.disks.iter().map(|disk| disk.name.clone()).collect());
    assert_eq!(
        names,
        Some(vec!["root".to_owned(), "data".to_owned()]),
        "the caller never sees the refusal of a capture that a plug crossed: {point:?}"
    );
    assert_eq!(points(&follower), 1);
}

#[tokio::test]
async fn an_unplug_agreed_just_before_the_capture_leaves_its_block_out() {
    let follower = Lagging::level(running(&["root", "data"]));
    let mut once = true;
    *follower.crossing.lock().expect("crossing") = Box::new(move |leader| {
        if std::mem::take(&mut once) {
            unplugged(leader, "data");
        }
    });
    let point = captured(&follower, capture())
        .await
        .map_err(|status| status.message().to_owned());
    assert_eq!(
        point.map(|point| point.disks.len()),
        Ok(1),
        "the caller never sees the refusal of a capture that an unplug crossed"
    );
}

#[tokio::test]
async fn any_other_refusal_is_the_callers_at_once() {
    let mut stopped = running(&["root"]);
    crate::machines_held::change(&mut stopped, 0, |machine| {
        machine.wanted = Phase::Stopped as i32
    });
    crate::machines_held::change(&mut stopped, 0, |machine| {
        machine.phase = Phase::Stopped as i32
    });
    let follower = Lagging::level(stopped);
    let mut plugs = 0;
    *follower.crossing.lock().expect("crossing") = Box::new(move |leader| {
        plugs += 1;
        plugged(leader, &format!("plugged-{plugs}"));
    });
    let refused = captured(&follower, capture())
        .await
        .expect_err("a stopped machine is not captured");
    assert_eq!(
        failure::detail_name(&refused).as_deref(),
        Some("virtax.machine.WrongPhase"),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_caller_that_gives_up_while_plugs_keep_crossing_ends_the_call_with_nothing_half_done() {
    let follower = Lagging::level(running(&["root"]));
    let mut plugged_in = false;
    *follower.crossing.lock().expect("crossing") = Box::new(move |leader| {
        plugged_in = !plugged_in;
        if !plugged_in {
            unplugged(leader, "data");
        } else {
            plugged(leader, "data");
        }
    });
    let given_up =
        tokio::time::timeout(Duration::from_millis(200), captured(&follower, capture())).await;
    assert!(given_up.is_err(), "the call goes on while plugs cross it");
    let leader = follower.leader.lock().expect("leader");
    assert!(
        leader.table::<virtax_cluster::state::Points>().is_empty(),
        "no try was taken in part"
    );
    assert!(
        leader.table::<virtax_cluster::state::Disks>().is_empty(),
        "no disk of a capture is left"
    );
}

fn nothing() -> State {
    State::from(proto::State {
        rules: 5,
        ..Default::default()
    })
}

fn arriving(blocks: &[&str]) -> State {
    let mut state = running(blocks);
    crate::machines_held::change(&mut state, 0, |machine| {
        machine.arriving = Some(proto::Arriving {
            from: "w0".to_owned(),
        });
    });
    state
}

fn same(answered: &tonic::Status, before: &tonic::Status) {
    assert_eq!(answered.code(), before.code());
    assert_eq!(answered.message(), before.message());
    assert_eq!(answered.details(), before.details());
}

#[tokio::test]
async fn a_capture_asked_of_a_follower_that_has_not_seen_the_machine_is_decided_by_the_cluster() {
    let follower = Lagging::new(nothing(), running(&["root", "data"]));
    let point = captured(&follower, capture())
        .await
        .map_err(|status| status.message().to_owned());
    assert_eq!(
        point.map(|point| point.disks.len()),
        Ok(2),
        "the cluster has the machine, and its blocks are read once this node has seen it"
    );
}

#[tokio::test]
async fn a_capture_of_a_machine_the_cluster_does_not_have_is_answered_as_before() {
    let refused = captured(&Lagging::level(nothing()), capture())
        .await
        .expect_err("no such machine");
    same(&refused, &super::no_such_machine("mch_m"));
}

#[tokio::test]
async fn a_follower_that_still_sees_the_machine_arriving_leaves_the_capture_to_the_cluster() {
    let follower = Lagging::new(arriving(&["root"]), running(&["root"]));
    let point = captured(&follower, capture())
        .await
        .map_err(|status| failure::detail_name(&status));
    assert_eq!(
        point.map(|point| point.disks.len()),
        Ok(1),
        "the cluster has let the disks go"
    );
}

#[tokio::test]
async fn a_capture_the_cluster_refuses_for_disks_not_let_go_is_answered_as_before() {
    let held = arriving(&["root"]);
    let before = failure::of_refusal(
        virtax_cluster::apply::capture_refused(&held.clone(), "mch_m").expect("refused"),
    );
    let refused = captured(&Lagging::level(held), capture())
        .await
        .expect_err("not let go");
    same(&refused, &before);
}
