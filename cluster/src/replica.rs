use openraft::async_runtime::watch::WatchReceiver;
use openraft::raft::{AppendEntriesRequest, VoteRequest};
use openraft::type_config::alias::{SnapshotMetaOf, SnapshotOf, VoteOf};
use prost::Message;
use serde::Serialize;
use tonic::{Request, Response, Status};

use crate::proto::{
    LearnAnswer, LearnRequest, RestoreAnswer, RestoreRequest, VoteAnswer, VoteRequest as Asked,
    replica_server,
};
use std::sync::Arc;

use crate::heard::Heard;
use crate::raft::{Raft, Types};

pub struct Replica(Option<Raft>, Arc<Heard>);

impl Replica {
    pub(crate) fn new(raft: Option<Raft>, heard: Arc<Heard>) -> Self {
        Self(raft, heard)
    }

    fn raft(&self) -> Result<&Raft, Status> {
        self.0
            .as_ref()
            .ok_or_else(|| Status::unimplemented("this node keeps no copy of the cluster's state"))
    }
}

fn read<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, Status> {
    serde_json::from_slice(bytes).map_err(|error| Status::invalid_argument(error.to_string()))
}

fn answer<T: Serialize, E: std::fmt::Display>(result: Result<T, E>) -> Result<Vec<u8>, Status> {
    serde_json::to_vec(&result.map_err(|error| error.to_string()))
        .map_err(|error| Status::internal(error.to_string()))
}

#[tonic::async_trait]
impl replica_server::Replica for Replica {
    async fn learn(&self, request: Request<LearnRequest>) -> Result<Response<LearnAnswer>, Status> {
        let raft = self.raft()?;
        let request = request.into_inner();
        let mut rpc: AppendEntriesRequest<Types> = read(&request.raft)?;
        if !request.entries.is_empty() {
            rpc.entries = request
                .entries
                .iter()
                .map(|entry| crate::raft::entry::decode(entry))
                .collect::<Result<_, _>>()
                .map_err(|error| Status::invalid_argument(error.to_string()))?;
        }
        let result = raft
            .append_entries(rpc)
            .await
            .map(crate::raft::Appended::from);
        if matches!(result, Ok(crate::raft::Appended::Done(_))) {
            self.1.now();
        }
        let at = raft
            .metrics()
            .borrow_watched()
            .last_applied
            .as_ref()
            .map_or(0, |id| id.index);
        Ok(Response::new(LearnAnswer {
            at,
            raft: answer(result)?,
            reads_compact: true,
        }))
    }

    async fn restore(
        &self,
        request: Request<RestoreRequest>,
    ) -> Result<Response<RestoreAnswer>, Status> {
        let raft = self.raft()?;
        let request = request.into_inner();
        let (vote, meta): (VoteOf<Types>, SnapshotMetaOf<Types>) = read(&request.raft)?;
        let at = request.at;
        let snapshot = SnapshotOf::<Types, Vec<u8>> {
            meta,
            snapshot: request.state.unwrap_or_default().encode_to_vec(),
        };
        let result = raft.install_full_snapshot(vote, snapshot).await;
        Ok(Response::new(RestoreAnswer {
            at,
            raft: answer(result)?,
        }))
    }

    async fn vote(&self, request: Request<Asked>) -> Result<Response<VoteAnswer>, Status> {
        let raft = self.raft()?;
        let rpc: VoteRequest<Types> = read(&request.into_inner().raft)?;
        let asked = rpc.vote;
        let result = raft.vote(rpc).await;
        let granted = result
            .as_ref()
            .is_ok_and(|answer| answer.is_granted_to(&asked));
        Ok(Response::new(VoteAnswer {
            granted,
            raft: answer(result)?,
        }))
    }
}
