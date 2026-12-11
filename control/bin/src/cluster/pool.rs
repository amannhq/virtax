use std::collections::{BTreeMap, BTreeSet};

use virtax_cluster::proto::PoolStretch;
use virtax_cluster::state::{PoolSizes, Pools};
use virtax_control_api::cluster::{PoolAnswer, PoolHandedTo, PoolVolumeSeen};

const LEAST_KEPT: u64 = 64 << 30;

fn length(stretch: &PoolStretch) -> u64 {
    stretch.to.saturating_sub(stretch.from)
}

/// The pool as the state the handler answers from has it: [`seen`] of
/// [`Agrees::state`](crate::api::Agrees::state).
pub fn answer(agrees: &impl crate::api::Agrees) -> PoolAnswer {
    seen(&agrees.state())
}

/// Every volume of the pool as the state has it: its size as the workers
/// see it, what layers hold in it, what is handed to workers, and both for
/// each worker; with what is kept for what is new.
pub fn seen(state: &virtax_cluster::state::State) -> PoolAnswer {
    let common = state
        .table::<Pools>()
        .highest::<virtax_cluster::state::BySegment>()
        .copied()
        .unwrap_or(virtax_cluster::apply::SEGMENT);
    let mut stretches: BTreeMap<&str, BTreeMap<u64, (u64, &str, u64)>> = BTreeMap::new();
    for row in state.table::<Pools>().in_order() {
        let (node, pool) = (row.node.as_str(), row.pool());
        let size = virtax_cluster::apply::segment_of(state, pool);
        for stretch in &pool.stretches {
            stretches
                .entry(stretch.pool.as_str())
                .or_default()
                .entry(stretch.from)
                .or_insert((stretch.to, node, size));
        }
    }
    let holder = |on: &str, at: u64| {
        stretches
            .get(on)?
            .range(..=at)
            .rev()
            .find(|(_, (to, _, _))| at < *to)
            .map(|(_, (_, node, size))| (*node, *size))
    };
    let names: BTreeSet<&str> = state
        .table::<PoolSizes>()
        .in_order()
        .map(|row| row.volume.as_str())
        .chain(state.table::<Pools>().in_order().flat_map(|row| {
            row.pool()
                .stretches
                .iter()
                .map(|stretch| stretch.pool.as_str())
        }))
        .chain(state.segments().volumes())
        .collect();
    let mut volumes = Vec::new();
    for name in names {
        let mut by: BTreeMap<&str, PoolHandedTo> = BTreeMap::new();
        for row in state.table::<Pools>().in_order() {
            let (node, pool) = (&row.node, row.pool());
            let handed: u64 = pool
                .stretches
                .iter()
                .filter(|stretch| stretch.pool == name)
                .map(length)
                .sum();
            if handed > 0 {
                by.insert(
                    node,
                    PoolHandedTo {
                        node: node.clone(),
                        handed,
                        used: 0,
                    },
                );
            }
        }
        let mut used = 0;
        for (_, at) in state.segments().taken().filter(|(on, _)| *on == name) {
            let (node, size) = match holder(name, at) {
                Some((node, size)) => (Some(node), size),
                None => (None, common),
            };
            used += size;
            if let Some(handed) = node.and_then(|node| by.get_mut(node)) {
                handed.used += size;
            }
        }
        volumes.push(PoolVolumeSeen {
            volume: name.to_owned(),
            size: state
                .table::<PoolSizes>()
                .get(&name.to_owned())
                .map_or(0, |row| row.size),
            used,
            handed: by.values().map(|to| to.handed).sum(),
            by: by.into_values().collect(),
        });
    }
    let total: u64 = volumes.iter().map(|volume| volume.size).sum();
    PoolAnswer {
        volumes,
        reserve: (total / 20).max(LEAST_KEPT).min(total / 2),
    }
}
