use std::collections::HashMap;
use std::sync::Arc;

use openraft::ServerState;
use openraft::async_runtime::watch::WatchReceiver;
use opentelemetry::metrics::ObservableGauge;
use opentelemetry::{KeyValue, global};
use virtax_program::telemetry::metrics::raft as metric_names;

use super::{Raft, id};
use crate::{Control, Repository};

pub struct MetricsGuard {
    _term: ObservableGauge<u64>,
    _is_leader: ObservableGauge<u64>,
    _log_index: ObservableGauge<u64>,
    _applied_index: ObservableGauge<u64>,
    _replication_lag: ObservableGauge<u64>,
}

pub fn observe(raft: &Raft, controls: &[Control], repository: Arc<Repository>) -> MetricsGuard {
    let meter = global::meter("virtax-cluster");
    let control_names: Arc<HashMap<u64, String>> = Arc::new(
        controls
            .iter()
            .map(|c| (id(&c.name), c.name.as_str().to_owned()))
            .collect(),
    );

    let term = {
        let rx = raft.metrics();
        meter
            .u64_observable_gauge(metric_names::TERM)
            .with_unit("1")
            .with_callback(move |observer| {
                let m = rx.borrow_watched();
                observer.observe(m.current_term, &[]);
            })
            .build()
    };

    let is_leader = {
        let rx = raft.metrics();
        meter
            .u64_observable_gauge(metric_names::IS_LEADER)
            .with_unit("1")
            .with_callback(move |observer| {
                let m = rx.borrow_watched();
                let value = u64::from(m.state == ServerState::Leader);
                observer.observe(value, &[]);
            })
            .build()
    };

    let log_index = {
        let rx = raft.metrics();
        meter
            .u64_observable_gauge(metric_names::LOG_INDEX)
            .with_unit("1")
            .with_callback(move |observer| {
                let m = rx.borrow_watched();
                observer.observe(m.last_log_index.unwrap_or(0), &[]);
            })
            .build()
    };

    let applied_index = {
        let rx = raft.metrics();
        meter
            .u64_observable_gauge(metric_names::APPLIED_INDEX)
            .with_unit("1")
            .with_callback(move |observer| {
                let m = rx.borrow_watched();
                observer.observe(m.last_applied.map_or(0, |applied| applied.index), &[]);
            })
            .build()
    };

    let replication_lag = {
        let rx = raft.metrics();
        meter
            .u64_observable_gauge(metric_names::REPLICATION_LAG)
            .with_unit("1")
            .with_callback(move |observer| {
                let m = rx.borrow_watched();
                if m.state != ServerState::Leader {
                    return;
                }
                let Some(replication) = &m.replication else {
                    return;
                };
                let head = m.last_log_index.unwrap_or(0);
                let (_, state) = repository.agreed();
                for (&peer_id, matched) in replication {
                    if peer_id == m.id {
                        continue;
                    }
                    let peer_name = control_names.get(&peer_id).cloned().or_else(|| {
                        state.members.iter().find_map(|member| {
                            let name = match member.node.as_ref().and_then(|l| l.kind.as_ref()) {
                                Some(crate::proto::learner::Kind::Worker(w)) => &w.name,
                                Some(crate::proto::learner::Kind::Ingress(i)) => &i.name,
                                None => return None,
                            };
                            let node_name = crate::NodeName::from(name.clone());
                            (id(&node_name) == peer_id).then(|| name.clone())
                        })
                    });
                    let Some(peer_name) = peer_name else {
                        continue;
                    };
                    let lag = head.saturating_sub(matched.map_or(0, |log_id| log_id.index));
                    observer.observe(lag, &[KeyValue::new("virtax.peer.name", peer_name)]);
                }
            })
            .build()
    };

    MetricsGuard {
        _term: term,
        _is_leader: is_leader,
        _log_index: log_index,
        _applied_index: applied_index,
        _replication_lag: replication_lag,
    }
}
