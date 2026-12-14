use std::time::Duration;

use tokio_util::sync::CancellationToken;
use virtax_cluster::proto::{Identify, Noted, change::Change};

use crate::api::Api;

const LOOK_EVERY: Duration = Duration::from_secs(1);

pub async fn give(api: Api, stop: CancellationToken) {
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(LOOK_EVERY) => {}
        }
        if !api.cluster.is_leader() {
            continue;
        }
        let state = api.state();
        if !virtax_cluster::rules::sixth(&state) || state.id().is_some() {
            continue;
        }
        drop(state);
        let mut id = [0; 16];
        if let Err(error) = getrandom::fill(&mut id) {
            tracing::warn!(%error, "no random bytes for the cluster's id; it is drawn again");
            continue;
        }
        let change = Change::Identify(Identify { id: id.to_vec() });
        if let Err(status) = api.propose::<Noted>(change).await {
            tracing::debug!(%status, "the cluster's id is not agreed yet");
        }
    }
}
