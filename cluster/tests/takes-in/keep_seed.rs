//! Written into the tree of the build before by cluster/tests/takes-in/make
//! as an example of its own: that build's node keeps the run of a
//! same_state seed, through its own `Log` and `Machine`. The seed's start is
//! installed as a snapshot at index 1, the first APPLIED changes are applied
//! (so the node keeps its state as it goes), and every change is in the log
//! and committed, so a start after it replays the rest.
//!
//!   keep_seed SEED RULES APPLIED OUT

#![allow(deprecated, reason = "the harness's modules build agreed states whole")]
#![allow(dead_code, reason = "the harness's modules, of which this uses a part")]

#[path = "../tests/same_state/adapter.rs"]
mod adapter;
#[path = "../tests/same_state/canonical.rs"]
mod canonical;
#[path = "../tests/same_state/generator.rs"]
mod generator;

use openraft::entry::RaftEntry;
use openraft::storage::{IOFlushed, RaftLogStorage, RaftStateMachine};
use openraft::type_config::alias::{CommittedLeaderIdOf, EntryOf, LogIdOf, SnapshotMetaOf};
use openraft::vote::RaftLeaderId;
use prost::Message;
use virtax_cluster::proto;
use virtax_cluster::raft::{Log, Machine, Proposal, Types};
use virtax_machine::proto as model;

fn id(index: u64) -> LogIdOf<Types> {
    LogIdOf::<Types>::new(CommittedLeaderIdOf::<Types>::new(1, 7), index)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (seed, rules, applied): (u64, u32, usize) = (
        args[0].parse().expect("SEED"),
        args[1].parse().expect("RULES"),
        args[2].parse().expect("APPLIED"),
    );
    let out = std::path::PathBuf::from(&args[3]);
    std::fs::create_dir_all(&out)?;
    let changes = generator::generated(seed, 1_500);
    let entries = || {
        changes.iter().enumerate().map(|(at, change)| {
            EntryOf::<Types>::new_normal(
                id(at as u64 + 2),
                Proposal {
                    from: String::from("ctl-0"),
                    change: change.encode_to_vec(),
                    trace: None,
                },
            )
        })
    };
    let mut log = Log::open(&out.join("log"))?;
    let mut machine = Machine::open(&out.join("state.sqlite"), &mut log).await?;
    let meta = SnapshotMetaOf::<Types> {
        last_log_id: Some(id(1)),
        last_membership: Default::default(),
    };
    machine
        .install_snapshot(&meta, generator::start(rules, seed))
        .await?;
    let all: Vec<_> = entries().collect();
    let last = all.last().map(|entry| entry.log_id).expect("entries");
    log.append(all, IOFlushed::noop()).await?;
    log.save_committed(Some(last)).await?;
    for chunk in entries().take(applied).collect::<Vec<_>>().chunks(100) {
        machine
            .apply(tokio_stream::iter(chunk.iter().cloned().map(|entry| Ok((entry, None)))))
            .await?;
    }
    drop(machine);
    drop(log);
    println!("kept seed {seed} rules {rules}: {} changes in the log, {applied} applied", changes.len());
    let _ = (std::any::type_name::<proto::State>(), std::any::type_name::<model::Size>(), adapter::apply);
    Ok(())
}
