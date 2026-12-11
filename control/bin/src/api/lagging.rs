use std::sync::{Arc, Mutex};

use prost::Message;
use tonic::Status;
use virtax_cluster::apply::{Outcome, apply};
use virtax_cluster::proto::{self, change};

use super::Agrees;
use crate::failure;

/// A follower whose copy of the state is `seen`, behind the leader's: the
/// leader applies every change proposed to its own, and the follower has
/// reached it once the change is answered.
pub struct Lagging {
    pub seen: Mutex<proto::State>,
    pub leader: Mutex<proto::State>,
    /// What others get agreed just before each change proposed here.
    pub crossing: Mutex<Crossing>,
}

pub type Crossing = Box<dyn FnMut(&mut proto::State) + Send>;

impl Lagging {
    pub fn new(seen: proto::State, leader: proto::State) -> Self {
        Self {
            seen: Mutex::new(seen),
            leader: Mutex::new(leader),
            crossing: Mutex::new(Box::new(|_| {})),
        }
    }

    /// A node that is not behind.
    pub fn level(state: proto::State) -> Self {
        Self::new(state.clone(), state)
    }
}

impl Agrees for Lagging {
    fn state(&self) -> Arc<virtax_cluster::state::State> {
        Arc::new(self.seen.lock().expect("seen").clone().into())
    }

    fn propose<A: Message + Default + Send>(
        &self,
        change: change::Change,
    ) -> impl Future<Output = Result<A, Status>> + Send {
        let mut leader = self.leader.lock().expect("leader");
        (self.crossing.lock().expect("crossing"))(&mut leader);
        let outcome = apply(
            &mut *leader,
            proto::Change {
                change: Some(change),
            },
        );
        *self.seen.lock().expect("seen") = leader.clone();
        let answer = match outcome {
            Outcome::Done(answer) => answer
                .decode::<A>()
                .map_err(|error| Status::internal(error.to_string())),
            Outcome::Refused(refusal) => Err(failure::of_refusal(refusal)),
        };
        async move {
            tokio::task::yield_now().await;
            answer
        }
    }
}
