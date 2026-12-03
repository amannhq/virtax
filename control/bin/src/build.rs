use std::time::Duration;

use tokio_util::sync::CancellationToken;
use virtax_cluster::proto::{Built, Noted, change::Change};

use crate::api::Api;

const EVERY: Duration = Duration::from_secs(10);

pub async fn tell(api: Api, stop: CancellationToken) {
    let own = api.cluster.node().name().to_string();
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(EVERY) => {}
        }
        let state = api.state();
        let recorded = state.control_builds.get(&own).cloned();
        let applies = state.control_applies.get(&own).copied();
        let told = virtax_cluster::rules::all_run(&state, virtax_cluster::BUILD)
            .then_some(virtax_cluster::APPLIES);
        if recorded.as_deref() == Some(virtax_cluster::BUILD) && (told.is_none() || applies == told)
        {
            continue;
        }
        let change = Change::Built(Built {
            node: own.clone(),
            build: String::from(virtax_cluster::BUILD),
            applies: told,
        });
        if let Err(status) = api.propose::<Noted>(change).await {
            tracing::debug!(%status, "this control node's build is not recorded yet");
        }
    }
}
