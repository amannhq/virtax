use std::sync::Arc;
use std::time::SystemTime;

use prost::Message;
use tonic::{Code, Status};
use virtax_cluster::Cluster;
use virtax_cluster::apply::Outcome;
use virtax_cluster::proto::{Change, State, change};

use crate::failure;

#[derive(Clone)]
pub struct Api {
    pub cluster: Arc<Cluster>,
    pub open: bool,
    pub pairings: crate::access::Pairings,
    pub signing: crate::signing::Signing,
}

impl Api {
    pub fn new(cluster: Arc<Cluster>, open: bool) -> Self {
        Self {
            cluster,
            open,
            pairings: crate::access::Pairings::default(),
            signing: crate::signing::Signing::default(),
        }
    }

    pub fn state(&self) -> State {
        self.cluster.repository().state()
    }

    pub async fn propose<A: Message + Default>(&self, change: change::Change) -> Result<A, Status> {
        let (at, outcome) = self
            .cluster
            .proposer()
            .propose(Change {
                change: Some(change),
            })
            .await
            .map_err(|_| failure::no_leader())?;
        self.cluster.repository().reached(at).await;
        match outcome {
            Some(Outcome::Done(answer)) => answer
                .decode::<A>()
                .map_err(|error| Status::internal(error.to_string())),
            Some(Outcome::Refused(refusal)) => Err(failure::encoded(
                Code::from_i32(refusal.code),
                &refusal.reason,
                &refusal.detail_type,
                refusal.detail,
            )),
            None => Err(Status::internal("the change was agreed without an answer")),
        }
    }
}

pub fn now() -> prost_types::Timestamp {
    prost_types::Timestamp::from(SystemTime::now())
}

pub fn new_id(kind: &str) -> String {
    let mut bytes = [0u8; 10];
    // SAFETY: the buffer is valid for writes of its whole length for the duration of the call.
    let filled = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    if usize::try_from(filled).ok() != Some(bytes.len()) {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        bytes.copy_from_slice(&nanos.to_le_bytes()[..10]);
    }
    let mut id = String::with_capacity(kind.len() + 1 + bytes.len() * 2);
    id.push_str(kind);
    id.push('-');
    for byte in bytes {
        id.push_str(&format!("{byte:02x}"));
    }
    id
}

impl Api {
    pub fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, Status> {
        let key = self.cluster.common().kek.as_ref().ok_or_else(|| {
            Status::failed_precondition("the configuration has no kek to keep secrets with")
        })?;
        virtax_cluster::kek::seal(key, plain).map_err(|error| Status::internal(error.to_string()))
    }
}
