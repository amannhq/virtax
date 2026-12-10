//! The cluster's state at the shapes the data layer is measured at: as many
//! machines as staging has, and 1,000, 10,000 and 25,000, each made by the
//! changes that make a machine (its disk, ready, the machine on a worker,
//! running, places held for its live layer), applied as a node applies them.
//!
//! cargo test --release -p virtax-cluster --test shapes -- --ignored --nocapture

use std::time::{Duration, Instant};

use virtax_cluster::apply::apply_to;
use virtax_cluster::proto::{self, Change, change, reported};
use virtax_cluster::state::State;
use virtax_machine::proto as model;

/// The shapes, by name and machines. Staging's count is the one it had when
/// this was written; set it again from `vx machine list` when it moves.
pub const SHAPES: [(&str, usize); 4] = [
    ("staging", 120),
    ("1,000", 1_000),
    ("10,000", 10_000),
    ("25,000", 25_000),
];

fn made(what: change::Change) -> Change {
    Change { change: Some(what) }
}

fn report(what: reported::Reported) -> Change {
    made(change::Change::Reported(proto::Reported {
        reported: Some(what),
        ..Default::default()
    }))
}

/// The changes that make machine `n`.
pub fn machine(n: usize) -> Vec<Change> {
    let disk = format!("dsk_{n:05}");
    let id = format!("mch_{n:05}");
    let mut changes = vec![
        made(change::Change::CreateDisk(proto::CreateDisk {
            id: disk.clone(),
            made: None,
            size: 1 << 30,
            described: None,
            live: format!("{disk}-live"),
            base: format!("{disk}-base"),
        })),
        report(reported::Reported::Ready(proto::ReadyDisk {
            disk: disk.clone(),
            size: 0,
            says: None,
        })),
        made(change::Change::CreateMachine(proto::CreateMachine {
            id: id.clone(),
            made: None,
            start: Some(model::Start {
                from: Some(model::start::From::Efi(model::FromEfi {
                    disk: disk.clone(),
                    size: Some(model::Size {
                        cpus: 2,
                        memory: 1 << 30,
                        most: None,
                    }),
                })),
            }),
            described: None,
            devices: Vec::new(),
            on: String::from("w1"),
        })),
        report(reported::Reported::Transition(proto::Transition {
            machine: id,
            to: model::Phase::Running as i32,
            on: String::from("w1"),
        })),
    ];
    for s in 0..4u64 {
        changes.push(report(reported::Reported::Granted(reported::Granted {
            granted: Some(proto::Segment {
                on: String::from("pool-0"),
                at: ((n as u64) * 4 + s) << 26,
                r#use: None,
            }),
            to: Some(proto::StoredLayerName {
                name: Some(proto::stored_layer_name::Name::Disk(format!("{disk}-live"))),
            }),
            by: String::from("w1"),
            also: Vec::new(),
        })));
    }
    changes
}

/// The state with `machines` machines.
pub fn shaped(machines: usize) -> State {
    let mut state = State::from(proto::State {
        rules: 4,
        ..Default::default()
    });
    let setup = [
        made(change::Change::Join(proto::JoinNode {
            name: String::from("w1"),
            at: String::from("10.0.0.1"),
            kind: proto::NodeKind::Worker as i32,
            applies: Some(virtax_cluster::APPLIES),
        })),
        made(change::Change::Capacity(proto::Capacity {
            node: String::from("w1"),
            cpus: 1_000_000,
            memory_total: 1 << 50,
            ..Default::default()
        })),
    ];
    for change in setup.into_iter().chain((0..machines).flat_map(machine)) {
        let _ = apply_to(&mut state, change);
    }
    state
}

fn timed<T>(what: impl FnOnce() -> T) -> (T, Duration) {
    let started = Instant::now();
    let done = what();
    (done, started.elapsed())
}

#[test]
#[ignore = "a measurement, run in release"]
fn what_holding_the_state_costs_at_each_shape() {
    for (name, machines) in SHAPES {
        let (state, made) = timed(|| shaped(machines));
        let (copy, cloned) = timed(|| state.clone());
        let (bytes, encoded) = timed(|| state.encode());
        let mut next = copy;
        let (_, applied) = timed(|| {
            for change in machine(machines) {
                let _ = apply_to(&mut next, change);
            }
        });
        println!(
            "virtax-try: shape {name}: {} machines, {} places, {} bytes; made in {made:?}; a copy {cloned:?}; written whole {encoded:?}; one more machine's six changes {applied:?}",
            state.machines.len(),
            state.segments().len(),
            bytes.len()
        );
    }
}

#[test]
fn the_staging_shape_has_its_machines() {
    let state = shaped(SHAPES[0].1);
    assert_eq!(state.machines.len(), SHAPES[0].1);
}
