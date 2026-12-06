use openraft::entry::RaftEntry;
use openraft::storage::IOFlushed;
use openraft::type_config::alias::CommittedLeaderIdOf;
use openraft::vote::RaftLeaderId;

use super::*;
use crate::proto::{self, change::Change as Kind};
use crate::raft::Proposal;

fn id(index: u64) -> LogIdOf<Types> {
    LogIdOf::<Types>::new(CommittedLeaderIdOf::<Types>::new(1, 7), index)
}

fn entry(index: u64, change: Kind) -> EntryOf<Types> {
    EntryOf::<Types>::new_normal(
        id(index),
        Proposal {
            from: String::from("ctl-0"),
            change: proto::Change {
                change: Some(change),
            }
            .encode_to_vec(),
            trace: None,
        },
    )
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % sides
    }
}

/// The change at `index` of a run cast by `dice`: workers join and drain,
/// networks are made, renamed and removed, some of them refused.
fn change(index: u64, dice: &mut Dice) -> Kind {
    let earlier = |dice: &mut Dice| index.saturating_sub(1 + dice.roll(20));
    match dice.roll(5) {
        0 => Kind::Join(proto::JoinNode {
            name: format!("w{index}"),
            at: format!("10.0.{}.{}", index / 200, index % 200),
            kind: proto::NodeKind::Worker as i32,
            applies: None,
        }),
        1 => Kind::Drain(proto::DrainNode {
            node: format!("w{}", earlier(dice)),
        }),
        2 => Kind::CreateNetwork(proto::CreateNetwork {
            id: format!("n{index}"),
            made: None,
            described: None,
            range: None,
        }),
        3 => Kind::UpdateNetwork(proto::UpdateNetwork {
            network: format!("n{}", earlier(dice)),
            described: Some(virtax_machine::proto::Described {
                name: Some(format!("named at {index}")),
                labels: None,
                tags: None,
            }),
        }),
        _ => Kind::RemoveNetwork(proto::RemoveNetwork {
            network: format!("n{}", earlier(dice)),
        }),
    }
}

/// What applying entries makes, apart from any machine: the reference the
/// readers' state and the machine's own are compared with.
struct Reference(Kept);

impl Reference {
    fn new() -> Self {
        Self(Kept {
            applied: None,
            membership: StoredMembershipOf::<Types>::default(),
            state: State::default(),
        })
    }

    fn apply(&mut self, entry: EntryOf<Types>) {
        applied_one(&mut self.0, &crate::told::Told::default(), entry).expect("applied");
    }

    fn bytes(&self) -> Vec<u8> {
        self.0.state.encode_to_vec()
    }
}

async fn open(directory: &std::path::Path) -> (Log, Machine) {
    let mut log = Log::open(&directory.join("log")).expect("the log opens");
    let machine = Machine::open(&directory.join("state.sqlite"), &mut log)
        .await
        .expect("the state opens");
    (log, machine)
}

async fn applied(log: &mut Log, machine: &mut Machine, entries: Vec<EntryOf<Types>>) {
    let last = entries.last().map(|entry| entry.log_id).expect("entries");
    log.append(entries.clone(), IOFlushed::noop())
        .await
        .expect("appended");
    log.save_committed(Some(last)).await.expect("committed");
    machine
        .apply(tokio_stream::iter(
            entries.into_iter().map(|entry| Ok((entry, None))),
        ))
        .await
        .expect("applied");
}

/// What readers have and what the machine applied, against `reference`.
fn same(machine: &Machine, reference: &Reference, case: &str) {
    let current = machine.shared().current();
    assert_eq!(
        current.at.0,
        reference.0.applied.map_or(0, |id| id.index),
        "{case}: the position"
    );
    assert!(
        current.state.encode_to_vec() == reference.bytes(),
        "{case}: what readers have is the state as applied"
    );
    assert!(
        machine.kept.state.encode_to_vec() == reference.bytes(),
        "{case}: the machine's own state is the state as applied"
    );
}

#[tokio::test]
async fn what_readers_have_is_the_state_as_applied_after_every_batch_of_a_long_random_run() {
    for seed in 1..=6 {
        let directory = tempfile::tempdir().expect("a directory");
        let (mut log, mut machine) = open(directory.path()).await;
        let mut reference = Reference::new();
        let mut dice = Dice(seed);
        let mut held: Vec<(Current, Vec<u8>, u64)> = Vec::new();
        let mut next = 1;
        let mut snapshot_at = 150 + dice.roll(100);
        for batch in 0..300u64 {
            let case = format!("seed {seed}, batch {batch}");
            if next > snapshot_at {
                snapshot_at = u64::MAX;
                let ahead = 1 + dice.roll(40);
                let skipped: Vec<EntryOf<Types>> = (next..next + ahead)
                    .map(|index| entry(index, change(index, &mut dice)))
                    .collect();
                log.append(skipped.clone(), IOFlushed::noop())
                    .await
                    .expect("appended");
                for one in skipped {
                    reference.apply(one);
                }
                next += ahead;
                let meta = SnapshotMetaOf::<Types> {
                    last_log_id: reference.0.applied,
                    last_membership: reference.0.membership.clone(),
                };
                machine
                    .install_snapshot(&meta, reference.bytes())
                    .await
                    .expect("the snapshot is installed");
                same(&machine, &reference, &format!("{case}: after a snapshot"));
            }
            let size = 1 + dice.roll(8);
            let entries: Vec<EntryOf<Types>> = (next..next + size)
                .map(|index| entry(index, change(index, &mut dice)))
                .collect();
            next += size;
            for one in entries.clone() {
                reference.apply(one);
            }
            applied(&mut log, &mut machine, entries).await;
            same(&machine, &reference, &case);
            for (copy, bytes, _) in &held {
                assert!(
                    copy.state.encode_to_vec() == *bytes,
                    "{case}: a copy a reader holds never changes"
                );
            }
            held.retain(|(_, _, until)| *until > batch);
            if dice.roll(4) == 0 {
                let copy = machine.shared().current();
                let bytes = copy.state.encode_to_vec();
                held.push((copy, bytes, batch + 1 + dice.roll(6)));
            }
        }
        assert_eq!(
            snapshot_at,
            u64::MAX,
            "seed {seed}: a snapshot was installed"
        );
    }
}

#[tokio::test]
async fn a_snapshot_installed_while_a_reader_holds_a_copy_replaces_both_copies() {
    let directory = tempfile::tempdir().expect("a directory");
    let (mut log, mut machine) = open(directory.path()).await;
    let mut reference = Reference::new();
    let mut dice = Dice(7);
    let first: Vec<EntryOf<Types>> = (1..=5)
        .map(|index| entry(index, change(index, &mut dice)))
        .collect();
    for one in first.clone() {
        reference.apply(one);
    }
    applied(&mut log, &mut machine, first).await;
    let holding = machine.shared().current();
    let held = holding.state.encode_to_vec();
    let skipped: Vec<EntryOf<Types>> = (6..=20)
        .map(|index| entry(index, change(index, &mut dice)))
        .collect();
    log.append(skipped.clone(), IOFlushed::noop())
        .await
        .expect("appended");
    for one in skipped {
        reference.apply(one);
    }
    let meta = SnapshotMetaOf::<Types> {
        last_log_id: reference.0.applied,
        last_membership: reference.0.membership.clone(),
    };
    machine
        .install_snapshot(&meta, reference.bytes())
        .await
        .expect("installed");
    same(&machine, &reference, "after the snapshot");
    let after: Vec<EntryOf<Types>> = (21..=24)
        .map(|index| entry(index, change(index, &mut dice)))
        .collect();
    for one in after.clone() {
        reference.apply(one);
    }
    applied(&mut log, &mut machine, after).await;
    same(&machine, &reference, "a batch after the snapshot");
    assert!(
        holding.state.encode_to_vec() == held,
        "the reader's copy is untouched"
    );
}

#[tokio::test]
async fn a_state_kept_and_opened_again_is_both_copies() {
    let directory = tempfile::tempdir().expect("a directory");
    let mut reference = Reference::new();
    let mut dice = Dice(11);
    {
        let (mut log, mut machine) = open(directory.path()).await;
        machine.keep_after_entries = 1;
        for start in [1, 5, 9] {
            let entries: Vec<EntryOf<Types>> = (start..start + 4)
                .map(|index| entry(index, change(index, &mut dice)))
                .collect();
            for one in entries.clone() {
                reference.apply(one);
            }
            applied(&mut log, &mut machine, entries).await;
        }
        same(&machine, &reference, "before it stops");
    }
    let (mut log, mut machine) = open(directory.path()).await;
    same(&machine, &reference, "opened again");
    let entries: Vec<EntryOf<Types>> = (13..=16)
        .map(|index| entry(index, change(index, &mut dice)))
        .collect();
    for one in entries.clone() {
        reference.apply(one);
    }
    applied(&mut log, &mut machine, entries).await;
    same(&machine, &reference, "a batch after it opened again");
}

#[tokio::test]
async fn a_raise_of_the_rules_is_in_both_copies() {
    let directory = tempfile::tempdir().expect("a directory");
    let (mut log, mut machine) = open(directory.path()).await;
    let mut reference = Reference::new();
    let entries = vec![
        entry(
            1,
            Kind::Join(proto::JoinNode {
                name: String::from("w1"),
                at: String::from("10.0.0.1"),
                kind: proto::NodeKind::Worker as i32,
                applies: None,
            }),
        ),
        entry(
            2,
            Kind::Built(proto::Built {
                node: String::from("w1"),
                build: String::from("b"),
                applies: Some(proto::Applies { from: 1, to: 2 }),
            }),
        ),
        entry(3, Kind::RaiseRules(proto::RaiseRules { to: 2 })),
    ];
    for one in entries.clone() {
        reference.apply(one);
    }
    applied(&mut log, &mut machine, entries).await;
    same(&machine, &reference, "the raise");
    assert_eq!(crate::rules_of(&machine.shared().current().state), 2);
    assert_eq!(crate::rules_of(&machine.kept.state), 2);
    let after = vec![entry(
        4,
        Kind::CreateNetwork(proto::CreateNetwork {
            id: String::from("n4"),
            made: None,
            described: None,
            range: None,
        }),
    )];
    for one in after.clone() {
        reference.apply(one);
    }
    applied(&mut log, &mut machine, after).await;
    same(&machine, &reference, "a batch under the raised rules");
    assert_eq!(crate::rules_of(&machine.kept.state), 2);
}

#[tokio::test]
async fn a_snapshot_set_aside_leaves_both_copies_as_they_were() {
    let directory = tempfile::tempdir().expect("a directory");
    let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
    let mut machine = Machine::open_applying(
        &directory.path().join("state.sqlite"),
        &mut log,
        proto::Applies { from: 1, to: 1 },
    )
    .await
    .expect("the state opens");
    let mut reference = Reference::new();
    let mut dice = Dice(13);
    let first: Vec<EntryOf<Types>> = (1..=4)
        .map(|index| entry(index, change(index, &mut dice)))
        .collect();
    for one in first.clone() {
        reference.apply(one);
    }
    applied(&mut log, &mut machine, first).await;
    let newer = State {
        rules: 2,
        ..Default::default()
    };
    let meta = SnapshotMetaOf::<Types> {
        last_log_id: Some(id(30)),
        last_membership: StoredMembershipOf::<Types>::default(),
    };
    machine
        .install_snapshot(&meta, newer.encode_to_vec())
        .await
        .expect("set aside");
    assert!(machine.shared().held().is_some(), "the node is held up");
    let current = machine.shared().current();
    assert!(
        current.state.encode_to_vec() == reference.bytes(),
        "readers keep the state as it was"
    );
    assert!(
        machine.kept.state.encode_to_vec() == reference.bytes(),
        "so does the machine"
    );
}

#[tokio::test]
#[should_panic(expected = "applying a batch again ends where it did the first time")]
async fn a_copy_that_ends_elsewhere_is_never_silent() {
    let directory = tempfile::tempdir().expect("a directory");
    let (mut log, mut machine) = open(directory.path()).await;
    let mut dice = Dice(17);
    let first: Vec<EntryOf<Types>> = (1..=3)
        .map(|index| entry(index, change(index, &mut dice)))
        .collect();
    applied(&mut log, &mut machine, first).await;
    let next: Vec<EntryOf<Types>> = (4..=5)
        .map(|index| entry(index, change(index, &mut dice)))
        .collect();
    let reader = machine.shared().current();
    applied(&mut log, &mut machine, next).await;
    drop(reader);
    assert!(
        !machine.spares.is_empty(),
        "the copy the reader had is kept"
    );
    machine
        .spares
        .iter_mut()
        .for_each(|(_, spare)| Arc::make_mut(spare).rules = 99);
    machine.behind = true;
    machine.ready();
}
