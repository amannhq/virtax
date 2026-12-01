use std::time::Duration;

use tokio_util::sync::CancellationToken;
use virtax_cluster::proto::{Noted, SetOvercommit, change::Change};

use crate::api::Api;

const EVERY: Duration = Duration::from_secs(5);

pub async fn keep(api: Api, stop: CancellationToken) {
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(EVERY) => {}
        }
        if !api.cluster.is_leader() {
            continue;
        }
        let wanted = api.cluster.common().overcommit.proto();
        if api.state().overcommit.as_ref() == Some(&wanted) {
            continue;
        }
        match api
            .propose::<Noted>(Change::SetOvercommit(SetOvercommit {
                overcommit: Some(wanted),
            }))
            .await
        {
            Ok(_) => {
                tracing::info!("the cluster places by the overcommit ratio of the configuration")
            }
            Err(status) => tracing::warn!(%status, "the overcommit ratio is not recorded"),
        }
    }
}
