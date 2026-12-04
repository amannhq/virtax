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

fn joined(index: u64) -> EntryOf<Types> {
    EntryOf::<Types>::new_normal(
        id(index),
        Proposal {
            from: String::from("ctl-0"),
            change: proto::Change {
                change: Some(Kind::Join(proto::JoinNode {
                    name: format!("w{index}"),
                    at: format!("10.0.0.{index}"),
                    kind: proto::NodeKind::Worker as i32,
                    applies: None,
                })),
            }
            .encode_to_vec(),
            trace: None,
        },
    )
}

async fn applied(log: &mut Log, machine: &mut Machine, from: u64, to: u64) {
    log.append((from..=to).map(joined), IOFlushed::noop())
        .await
        .expect("appended");
    log.save_committed(Some(id(to))).await.expect("committed");
    machine
        .apply(tokio_stream::iter(
            (from..=to).map(|index| Ok((joined(index), None))),
        ))
        .await
        .expect("applied");
    machine.keep().expect("kept");
}

fn base_of(path: &std::path::Path) -> Option<u64> {
    Connection::open(path)
        .expect("the state")
        .query_row("SELECT applied FROM replay_base", [], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .expect("read")
        .and_then(|applied| serde_json::from_str::<Option<LogIdOf<Types>>>(&applied).ok())
        .flatten()
        .map(|id| id.index)
}

#[tokio::test]
async fn the_replay_base_moves_by_its_stride_and_the_log_is_purged_no_further_than_it() {
    let directory = tempfile::tempdir().expect("a directory");
    let state = directory.path().join("state.sqlite");
    let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
    let mut machine = Machine::open(&state, &mut log)
        .await
        .expect("the state opens");
    machine.replay_stride = 10;
    applied(&mut log, &mut machine, 1, 4).await;
    assert_eq!(base_of(&state), Some(4), "the first keep takes the base");
    applied(&mut log, &mut machine, 5, 12).await;
    assert_eq!(
        base_of(&state),
        Some(4),
        "the kept state passed it by less than the stride"
    );
    assert_eq!(
        machine.kept_at.load(Ordering::Acquire),
        5,
        "the log is kept from the base on"
    );
    applied(&mut log, &mut machine, 13, 15).await;
    assert_eq!(
        base_of(&state),
        Some(15),
        "past the stride the base moves up to the kept state"
    );
    assert_eq!(machine.kept_at.load(Ordering::Acquire), 16);
}

#[tokio::test]
async fn a_build_from_before_reads_the_kept_state_as_ever_and_a_purge_past_the_base_retakes_it() {
    let directory = tempfile::tempdir().expect("a directory");
    let state = directory.path().join("state.sqlite");
    {
        let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
        let mut machine = Machine::open(&state, &mut log)
            .await
            .expect("the state opens");
        machine.replay_stride = 100;
        applied(&mut log, &mut machine, 1, 3).await;
        applied(&mut log, &mut machine, 4, 9).await;
    }
    let (applied_by_old, _, _): (String, String, Vec<u8>) = Connection::open(&state)
        .expect("the state")
        .query_row("SELECT applied, membership, state FROM kept", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .expect("the query of the build before, unchanged");
    let kept: Option<LogIdOf<Types>> = serde_json::from_str(&applied_by_old).expect("json");
    assert_eq!(
        kept.map(|id| id.index),
        Some(9),
        "it reads the kept state, not the base"
    );
    assert_eq!(base_of(&state), Some(3));
    {
        let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
        log.kept().store(100, Ordering::Release);
        log.purge(id(6))
            .await
            .expect("a build from before purges past the base, as it may");
    }
    let mut log = Log::open(&directory.path().join("log")).expect("the log opens");
    let mut machine = Machine::open(&state, &mut log)
        .await
        .expect("it starts again");
    assert_eq!(
        machine.base, None,
        "a base the log no longer follows is dropped"
    );
    machine.replay_stride = 100;
    applied(&mut log, &mut machine, 10, 10).await;
    assert_eq!(
        base_of(&state),
        Some(10),
        "and taken again at the next keep"
    );
}
