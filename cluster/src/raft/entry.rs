//! The two forms an agreed entry is kept and sent in: text, as every build
//! that applies rules 1 to 2 keeps and reads it, and compact, a
//! [`proto::CompactEntry`] behind [`COMPACT`], as rules 3 keep and send it.
//! Both are read always.

use std::io;

use openraft::EntryPayload;
use openraft::entry::RaftEntry;
use openraft::type_config::alias::{CommittedLeaderIdOf, EntryOf, LogIdOf, MembershipOf};
use openraft::vote::RaftLeaderId;
use prost::Message;

use super::{Proposal, TraceEnvelope, Types, io as failed};
use crate::proto::{self, compact_entry};

/// The first byte of a compact entry. A text entry starts with `{`.
pub(crate) const COMPACT: u8 = 0x01;
/// The rules from which a node keeps and sends entries compact.
pub(crate) const COMPACT_RULES: u32 = 3;

/// `entry`, compact when `compact`, as text otherwise.
pub(crate) fn encode(entry: &EntryOf<Types>, compact: bool) -> io::Result<Vec<u8>> {
    if !compact {
        return serde_json::to_vec(entry).map_err(failed);
    }
    let payload = match &entry.payload {
        EntryPayload::Blank => compact_entry::Payload::Blank(compact_entry::Blank {}),
        EntryPayload::Normal(proposal) => {
            compact_entry::Payload::Proposed(compact_entry::Proposed {
                from: proposal.from.clone(),
                change: proposal.change.clone(),
                trace: proposal.trace.clone().map(|trace| proto::TraceContext {
                    traceparent: trace.traceparent,
                    tracestate: trace.tracestate,
                }),
            })
        }
        EntryPayload::Membership(membership) => {
            compact_entry::Payload::Membership(serde_json::to_vec(membership).map_err(failed)?)
        }
    };
    let compact = proto::CompactEntry {
        term: entry.log_id.leader_id.term,
        leader: entry.log_id.leader_id.node_id,
        index: entry.log_id.index,
        payload: Some(payload),
    };
    let mut bytes = Vec::with_capacity(1 + compact.encoded_len());
    bytes.push(COMPACT);
    compact.encode(&mut bytes).map_err(failed)?;
    Ok(bytes)
}

/// The entry `bytes` hold, in either form.
pub(crate) fn decode(bytes: &[u8]) -> io::Result<EntryOf<Types>> {
    let Some((&COMPACT, rest)) = bytes.split_first() else {
        return serde_json::from_slice(bytes).map_err(failed);
    };
    let compact = proto::CompactEntry::decode(rest).map_err(failed)?;
    let log_id = LogIdOf::<Types>::new(
        CommittedLeaderIdOf::<Types>::new(compact.term, compact.leader),
        compact.index,
    );
    Ok(match compact.payload {
        Some(compact_entry::Payload::Blank(_)) => EntryOf::<Types>::new_blank(log_id),
        Some(compact_entry::Payload::Proposed(proposed)) => EntryOf::<Types>::new_normal(
            log_id,
            Proposal {
                from: proposed.from,
                change: proposed.change,
                trace: proposed.trace.map(|trace| TraceEnvelope {
                    traceparent: trace.traceparent,
                    tracestate: trace.tracestate,
                }),
            },
        ),
        Some(compact_entry::Payload::Membership(membership)) => EntryOf::<Types>::new_membership(
            log_id,
            serde_json::from_slice::<MembershipOf<Types>>(&membership).map_err(failed)?,
        ),
        None => return Err(io::Error::other("a compact entry with no payload")),
    })
}

#[cfg(test)]
#[path = "entry_tests.rs"]
mod tests;
