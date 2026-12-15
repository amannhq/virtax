use std::time::Duration;

use tokio_util::sync::CancellationToken;
use virtax_cluster::proto::{Identify, Noted, change::Change};

use crate::api::Api;

const LOOK_EVERY: Duration = Duration::from_secs(1);

/// Whether the leader gives the cluster an id: only from the sixth rules,
/// and only while it has none.
pub fn wanted(state: &virtax_cluster::state::State) -> bool {
    virtax_cluster::rules::sixth(state) && state.id().is_none()
}

pub async fn give(api: Api, stop: CancellationToken) {
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(LOOK_EVERY) => {}
        }
        if !api.cluster.is_leader() {
            continue;
        }
        if !wanted(&api.state()) {
            continue;
        }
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

#[cfg(test)]
mod tests {
    use virtax_cluster::proto;
    use virtax_cluster::state::State;

    use super::wanted;

    #[test]
    fn no_id_is_drawn_below_the_sixth_rules_nor_once_there_is_one() {
        let at = |rules| {
            State::from(proto::State {
                rules,
                ..Default::default()
            })
        };
        assert!(!wanted(&at(5)));
        assert!(wanted(&at(6)));
        let given = State::from(proto::State {
            rules: 6,
            id: vec![1; 16],
            ..Default::default()
        });
        assert!(!wanted(&given));
    }
}
