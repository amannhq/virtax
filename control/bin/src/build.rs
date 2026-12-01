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
        let recorded = api.state().control_builds.get(&own).cloned();
        if recorded.as_deref() == Some(virtax_cluster::BUILD) {
            continue;
        }
        let change = Change::Built(Built {
            node: own.clone(),
            build: String::from(virtax_cluster::BUILD),
        });
        if let Err(status) = api.propose::<Noted>(change).await {
            tracing::debug!(%status, "this control node's build is not recorded yet");
        }
    }
}
