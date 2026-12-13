pub(crate) mod entry;
mod log;
mod machine;
pub(crate) mod made;
#[cfg(feature = "telemetry")]
pub mod metrics;
#[cfg(not(feature = "telemetry"))]
pub mod metrics {
    use std::sync::Arc;

    use crate::{Control, Repository};

    pub struct MetricsGuard;

    pub fn observe(_: &super::Raft, _: &[Control], _: Arc<Repository>) -> MetricsGuard {
        MetricsGuard
    }

    pub fn proposed(_: &'static str) {}

    pub fn copy_differed() {}

    pub fn places_first_missed() {}

    pub fn copy_brought_up() {}

    pub fn copy_copied() {}
}
mod network;

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::apply::Outcome;
use crate::node::NodeName;

pub use log::Log;
pub(crate) use machine::receiving_place;
pub use machine::{Current, Machine, Shared, Snapshot};
pub use network::Network;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceEnvelope {
    pub traceparent: String,
    pub tracestate: Option<String>,
}

impl From<virtax_program::TraceContext> for TraceEnvelope {
    fn from(trace: virtax_program::TraceContext) -> Self {
        Self {
            traceparent: trace.traceparent,
            tracestate: trace.tracestate,
        }
    }
}

impl From<TraceEnvelope> for virtax_program::TraceContext {
    fn from(trace: TraceEnvelope) -> Self {
        Self {
            traceparent: trace.traceparent,
            tracestate: trace.tracestate,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub from: String,
    pub change: Vec<u8>,
    #[serde(default)]
    pub trace: Option<TraceEnvelope>,
}

impl fmt::Display for Proposal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a change from {}", self.from)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    pub at: u64,
    pub outcome: Option<Outcome>,
}

openraft::declare_raft_types!(
    pub Types:
        D = Proposal,
        R = Applied,
        Node = openraft::BasicNode,
);

pub type Raft = openraft::Raft<Types, Machine>;

pub fn id(name: &NodeName) -> u64 {
    name.as_str()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

#[derive(Debug, thiserror::Error)]
pub enum Unstarted {
    #[error("cannot keep the log")]
    Log(#[source] std::io::Error),
    #[error("cannot keep the state")]
    State(#[source] std::io::Error),
    #[error("raft would not start")]
    Raft(#[source] anyhow::Error),
}

pub const ELECTION_TIMEOUT_MAX: u64 = 2000;

pub async fn start(
    name: &NodeName,
    keep: &Path,
    network: Network,
) -> Result<(Raft, Arc<Shared>), Unstarted> {
    start_applying(name, keep, network, crate::APPLIES).await
}

/// The store of a copy of a keep, opened; `None` when there is none.
fn copied_store(keep: &Path) -> std::io::Result<Option<crate::state::Keeper>> {
    let place = machine::store_place(&keep.join("state.sqlite"));
    if !made::finished(&place)? {
        return Ok(None);
    }
    crate::state::Keeper::open(&place).map(Some)
}

/// What [`replay`] came to.
#[derive(Debug)]
pub struct Replayed {
    /// Where it started: the snapshot set aside, the row store, the replay
    /// base or the kept state.
    pub from: Option<u64>,
    /// The last entry applied.
    pub at: u64,
    pub state: crate::state::State,
    /// Why this build applied nothing past `at`, when it is held up there:
    /// the state is then the one it was held up on.
    pub held: Option<String>,
}

/// Brings a COPY of a node's keep from a snapshot it set aside (which this
/// build installs, or is held up on), else from the row store (from rules 5,
/// where the database beside it was written for the last time at the raise
/// and the log is purged up to the store, so no replay base is kept), else
/// from its replay base, else from the state kept there when the log no
/// longer follows the base, to everything its log has committed (to `upto`
/// when given), by this build's rules. It refuses a log that lacks an entry
/// after the state it starts from (purged past it). A build held up on the
/// copy stops where it is held, and says why. Never point it at a keep a
/// node uses: it writes the base over the kept state.
pub async fn replay(keep: &Path, upto: Option<u64>) -> std::io::Result<Replayed> {
    replay_applying(keep, upto, crate::APPLIES).await
}

/// [`replay`], for a build that applies `applies`.
pub(crate) async fn replay_applying(
    keep: &Path,
    upto: Option<u64>,
    applies: crate::proto::Applies,
) -> std::io::Result<Replayed> {
    use openraft::RaftLogReader;
    use openraft::storage::RaftLogStorage;
    let index_of = |applied: String| {
        serde_json::from_str::<Option<openraft::type_config::alias::LogIdOf<Types>>>(&applied)
            .ok()
            .flatten()
            .map(|id| id.index)
    };
    let mut log = Log::open(&keep.join("log"))?;
    let purged = log
        .get_log_state()
        .await?
        .last_purged_log_id
        .map(|id| id.index);
    let rows: Option<Option<u64>> = match copied_store(keep)? {
        Some(keeper) => Some(
            keeper
                .position()
                .map_err(std::io::Error::from)?
                .and_then(|at| at.applied)
                .map(|id| id.index),
        ),
        None => None,
    };
    let connection =
        rusqlite::Connection::open(keep.join("state.sqlite")).map_err(std::io::Error::other)?;
    let aside: Option<u64> = connection
        .query_row("SELECT meta FROM set_aside", [], |row| {
            row.get::<_, String>(0)
        })
        .ok()
        .and_then(|meta| {
            serde_json::from_str::<openraft::type_config::alias::SnapshotMetaOf<Types>>(&meta).ok()
        })
        .and_then(|meta| meta.last_log_id)
        .map(|id| id.index);
    let kept = match (aside, rows) {
        (Some(aside), _) => Some(aside),
        (None, Some(rows)) => rows,
        (None, None) => {
            let kept: Option<u64> = connection
                .query_row("SELECT applied FROM kept", [], |row| {
                    row.get::<_, String>(0)
                })
                .ok()
                .and_then(index_of);
            let base: Option<u64> = connection
                .query_row("SELECT applied FROM replay_base", [], |row| {
                    row.get::<_, String>(0)
                })
                .ok()
                .and_then(index_of)
                .filter(|base| purged.is_none_or(|purged| purged <= *base))
                .filter(|base| kept.is_some_and(|kept| *base <= kept));
            match base {
                Some(base) => {
                    connection
                        .execute(
                            "UPDATE kept SET applied = b.applied, membership = b.membership, state = b.state
                             FROM (SELECT applied, membership, state FROM replay_base) AS b",
                            [],
                        )
                        .map_err(std::io::Error::other)?;
                    Some(base)
                }
                None => kept,
            }
        }
    };
    drop(connection);
    if let Some(purged) = purged
        && kept.is_none_or(|kept| purged > kept)
    {
        return Err(std::io::Error::other(format!(
            "the log is purged up to {purged}, past the kept state at {kept:?}: entries after the kept state are missing, so nothing can be replayed"
        )));
    }
    if let Some(committed) = log.read_committed().await?.map(|id| id.index) {
        let next = kept.map_or(0, |kept| kept + 1);
        if committed >= next && log.try_get_log_entries(next..next + 1).await?.is_empty() {
            return Err(std::io::Error::other(format!(
                "the log lacks entry {next}, the one after the kept state: nothing can be replayed"
            )));
        }
        if let Some(upto) = upto
            && upto < committed
        {
            if kept.is_some_and(|kept| kept > upto) {
                return Err(std::io::Error::other(format!(
                    "the copy starts at {kept:?}, past {upto}, where the replay was asked to stop"
                )));
            }
            let stop = log
                .try_get_log_entries(upto..=upto)
                .await?
                .first()
                .map(|entry| entry.log_id)
                .ok_or_else(|| std::io::Error::other(format!("the log lacks entry {upto}")))?;
            log.save_committed(Some(stop)).await?;
        }
    }
    let machine = Machine::open_applying(&keep.join("state.sqlite"), &mut log, applies).await?;
    let held = machine.shared().held();
    let current = machine.shared().current();
    Ok(Replayed {
        from: kept,
        at: current.at.0,
        state: crate::state::State::clone(&current.state),
        held,
    })
}

/// `start`, for a build that applies `applies`.
///
/// Its work is boxed here, so that a caller's future holds a pointer to it
/// and no caller has to box it to fit a thread's stack.
pub(crate) async fn start_applying(
    name: &NodeName,
    keep: &Path,
    network: Network,
    applies: crate::proto::Applies,
) -> Result<(Raft, Arc<Shared>), Unstarted> {
    Box::pin(started(name, keep, network, applies)).await
}

async fn started(
    name: &NodeName,
    keep: &Path,
    network: Network,
    applies: crate::proto::Applies,
) -> Result<(Raft, Arc<Shared>), Unstarted> {
    std::fs::create_dir_all(keep).map_err(Unstarted::Log)?;
    let mut log = Log::open(&keep.join("log")).map_err(Unstarted::Log)?;
    let machine = Box::pin(Machine::open_applying(
        &keep.join("state.sqlite"),
        &mut log,
        applies,
    ))
    .await
    .map_err(Unstarted::State)?;
    let shared = machine.shared();
    let config = openraft::Config {
        cluster_name: "virtax".to_owned(),
        heartbeat_interval: 250,
        election_timeout_min: 1000,
        election_timeout_max: ELECTION_TIMEOUT_MAX,
        allow_log_reversion: Some(true),
        max_payload_entries: crate::sizes::ENTRIES_AT_ONCE,
        ..Default::default()
    }
    .validate()
    .map_err(|error| Unstarted::Raft(error.into()))?;
    let network = network.following(log.rules());
    let raft = Box::pin(Raft::new(id(name), Arc::new(config), network, log, machine))
        .await
        .map_err(|error| Unstarted::Raft(error.into()))?;
    Ok((raft, shared))
}

pub(crate) fn io(error: impl std::error::Error + Send + Sync + 'static) -> std::io::Error {
    std::io::Error::other(error)
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Appended {
    Done(Option<openraft::type_config::alias::LogIdOf<Types>>),
    Conflict(openraft::type_config::alias::LogIdOf<Types>),
    HigherVote(openraft::type_config::alias::VoteOf<Types>),
}

impl From<openraft::raft::AppendResult<Types>> for Appended {
    fn from(result: openraft::raft::AppendResult<Types>) -> Self {
        match result {
            Ok(last) => Self::Done(last),
            Err(openraft::raft::AppendError::Conflict { log_id, .. }) => Self::Conflict(log_id),
            Err(openraft::raft::AppendError::HigherVote(vote)) => Self::HigherVote(vote),
        }
    }
}

impl From<Appended> for openraft::raft::AppendResult<Types> {
    fn from(appended: Appended) -> Self {
        match appended {
            Appended::Done(last) => Ok(last),
            Appended::Conflict(log_id) => {
                Err(openraft::raft::AppendError::Conflict { log_id, hint: None })
            }
            Appended::HigherVote(vote) => Err(openraft::raft::AppendError::HigherVote(vote)),
        }
    }
}
