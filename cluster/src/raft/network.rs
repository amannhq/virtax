use std::future::Future;

use openraft::error::{NetworkError, RPCError, ReplicationClosed, StreamingError, Unreachable};
use openraft::network::{RPCOption, RaftNetworkFactory};
use openraft::raft::{
    AppendEntriesRequest, AppendResult, SnapshotResponse, VoteRequest, VoteResponse,
};
use openraft::type_config::alias::{SnapshotOf, VoteOf};
use openraft::{BasicNode, RaftNetworkV2};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tonic::transport::Channel;

use super::Types;
use crate::ports;
use crate::proof::{Carry, NodeProof};
use crate::proto::replica_client::ReplicaClient;
use crate::proto::{LearnRequest, RestoreRequest, VoteRequest as Asked};
use crate::sizes::{BYTES_AT_ONCE, LARGEST_MESSAGE};

#[derive(Clone)]
pub struct Network {
    proof: NodeProof,
}

impl Network {
    pub fn new(proof: NodeProof) -> Self {
        Self { proof }
    }
}

pub struct Peer {
    replica: Result<
        ReplicaClient<tonic::service::interceptor::InterceptedService<Channel, Carry>>,
        String,
    >,
}

impl RaftNetworkFactory<Types> for Network {
    type Network = Peer;

    async fn new_client(&mut self, _target: u64, node: &BasicNode) -> Peer {
        Peer {
            replica: virtax_program::tcp_channel(&node.addr, ports::REPLICA)
                .map(|channel| {
                    ReplicaClient::with_interceptor(channel, self.proof.carry())
                        .max_decoding_message_size(LARGEST_MESSAGE)
                        .max_encoding_message_size(LARGEST_MESSAGE)
                })
                .map_err(|error| error.to_string()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct Failed(String);

fn unreachable<E: std::error::Error>(why: impl ToString) -> RPCError<Types, E> {
    RPCError::Unreachable(Unreachable::new(&Failed(why.to_string())))
}

fn encode<T: Serialize, E: std::error::Error>(value: &T) -> Result<Vec<u8>, RPCError<Types, E>> {
    serde_json::to_vec(value).map_err(|error| RPCError::Network(NetworkError::new(&error)))
}

/// How many bytes `value` takes as it travels.
fn size<T: Serialize>(value: &T) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    match serde_json::to_writer(&mut count, value) {
        Ok(()) => count.0,
        Err(_) => usize::MAX,
    }
}

/// The first of `rpc`'s entries that together take no more than `most`
/// bytes, and always the first one: the follower answers how far it got,
/// and the leader sends the rest next.
fn bounded(mut rpc: AppendEntriesRequest<Types>, most: usize) -> AppendEntriesRequest<Types> {
    let mut taken = 0usize;
    let keep = rpc
        .entries
        .iter()
        .position(|entry| {
            taken = taken.saturating_add(size(entry));
            taken > most
        })
        .map_or(rpc.entries.len(), |over| over.max(1));
    rpc.entries.truncate(keep);
    rpc
}

fn decode<T: DeserializeOwned, E: std::error::Error>(
    bytes: &[u8],
) -> Result<T, RPCError<Types, E>> {
    serde_json::from_slice::<Result<T, String>>(bytes)
        .map_err(|error| RPCError::Network(NetworkError::new(&error)))?
        .map_err(|error| RPCError::Network(NetworkError::new(&Failed(error))))
}

impl Peer {
    fn replica<E: std::error::Error>(
        &mut self,
    ) -> Result<
        &mut ReplicaClient<tonic::service::interceptor::InterceptedService<Channel, Carry>>,
        RPCError<Types, E>,
    > {
        self.replica
            .as_mut()
            .map_err(|why| unreachable(why.clone()))
    }
}

impl RaftNetworkV2<Types> for Peer {
    type SnapshotData = Vec<u8>;

    async fn append_entries(
        &mut self,
        rpc: AppendEntriesRequest<Types>,
        _option: RPCOption,
    ) -> Result<AppendResult<Types>, RPCError<Types>> {
        let raft = encode(&bounded(rpc, BYTES_AT_ONCE))?;
        let answer = self
            .replica()?
            .learn(LearnRequest {
                changes: Vec::new(),
                raft,
            })
            .await
            .map_err(unreachable)?;
        decode::<super::Appended, _>(&answer.into_inner().raft).map(Into::into)
    }

    async fn vote(
        &mut self,
        rpc: VoteRequest<Types>,
        _option: RPCOption,
    ) -> Result<VoteResponse<Types>, RPCError<Types>> {
        let raft = encode(&rpc)?;
        let answer = self
            .replica()?
            .vote(Asked { r#for: None, raft })
            .await
            .map_err(unreachable)?;
        decode(&answer.into_inner().raft)
    }

    async fn full_snapshot(
        &mut self,
        vote: VoteOf<Types>,
        snapshot: SnapshotOf<Types, Vec<u8>>,
        _cancel: impl Future<Output = ReplicationClosed> + openraft::OptionalSend + 'static,
        _option: RPCOption,
    ) -> Result<SnapshotResponse<Types>, StreamingError<Types>> {
        let at = snapshot.meta.last_log_id.as_ref().map_or(0, |id| id.index);
        let raft = serde_json::to_vec(&(vote, snapshot.meta))
            .map_err(|error| StreamingError::Network(NetworkError::new(&error)))?;
        let state = prost::Message::decode(snapshot.snapshot.as_slice())
            .map_err(|error| StreamingError::Network(NetworkError::new(&error)))?;
        let replica = self
            .replica
            .as_mut()
            .map_err(|why| StreamingError::Unreachable(Unreachable::new(&Failed(why.clone()))))?;
        let answer = replica
            .restore(RestoreRequest {
                state: Some(state),
                at,
                raft,
            })
            .await
            .map_err(|error| StreamingError::Unreachable(Unreachable::new(&error)))?;
        serde_json::from_slice::<Result<SnapshotResponse<Types>, String>>(&answer.into_inner().raft)
            .map_err(|error| StreamingError::Network(NetworkError::new(&error)))?
            .map_err(|error| StreamingError::Network(NetworkError::new(&Failed(error))))
    }
}

#[cfg(test)]
mod bounded_tests;
