use std::time::Duration;

use tokio_util::sync::CancellationToken;
use virtax_cluster::proto::{
    Member, Membership, MoveMachine, Placed, State, change::Change, learner,
};
use virtax_machine::proto::Phase;

use crate::api::Api;

const EVERY: Duration = Duration::from_secs(5);
pub const AT_A_TIME: usize = 2;

fn draining(member: &Member) -> Option<&str> {
    if member.membership() != Membership::Draining {
        return None;
    }
    match member.node.as_ref()?.kind.as_ref()? {
        learner::Kind::Worker(worker) => Some(worker.name.as_str()),
        learner::Kind::Ingress(_) => None,
    }
}

fn movable(machine: &Placed) -> bool {
    matches!(
        Phase::try_from(machine.wanted),
        Ok(Phase::Running | Phase::Paused)
    )
}

pub fn wanted_moves(state: &State) -> Vec<(String, String)> {
    let mut moves = Vec::new();
    for worker in state.members.iter().filter_map(draining) {
        let on: Vec<&Placed> = state
            .machines
            .iter()
            .filter(|machine| machine.on.as_deref() == Some(worker) && movable(machine))
            .collect();
        let under_way = on.iter().filter(|machine| machine.moving.is_some()).count();
        moves.extend(
            on.iter()
                .filter(|machine| machine.moving.is_none())
                .take(AT_A_TIME.saturating_sub(under_way))
                .map(|machine| (machine.id.clone(), worker.to_owned())),
        );
    }
    moves
}

pub async fn drain(api: Api, stop: CancellationToken) {
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(EVERY) => {}
        }
        if !api.cluster.is_leader() {
            continue;
        }
        let state = api.state();
        for (machine, from) in wanted_moves(&state) {
            use tracing::Instrument;
            let span = tracing::info_span!(
                parent: None,
                "virtax.node.drain",
                otel.name = virtax_program::telemetry::metrics::spans::NODE_DRAIN,
                "virtax.node.name" = %from,
                "virtax.machine.id" = %machine,
            );
            match api
                .propose::<Placed>(Change::MoveMachine(MoveMachine {
                    machine: machine.clone(),
                    to: String::new(),
                    held_still_at_most: None,
                }))
                .instrument(span)
                .await
            {
                Ok(placed) => {
                    let to = placed.moving.unwrap_or_default();
                    tracing::info!(machine, from, to, "moving a machine off a draining worker");
                }
                Err(status) => {
                    tracing::info!(
                        machine,
                        from,
                        why = status.message(),
                        "a draining worker's machine stays for now"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use virtax_cluster::proto::Worker;

    fn worker(name: &str, membership: Membership) -> Member {
        let mut member = Member {
            node: Some(virtax_cluster::proto::Learner {
                kind: Some(learner::Kind::Worker(Worker {
                    name: name.to_owned(),
                    at: String::new(),
                })),
            }),
            ..Default::default()
        };
        member.set_membership(membership);
        member
    }

    fn machine(id: &str, on: &str, wanted: Phase, moving: Option<&str>) -> Placed {
        let mut placed = Placed {
            id: id.to_owned(),
            on: Some(on.to_owned()),
            moving: moving.map(str::to_owned),
            ..Default::default()
        };
        placed.set_wanted(wanted);
        placed
    }

    #[test]
    fn a_draining_worker_has_a_few_of_its_running_or_paused_machines_moved_at_a_time() {
        let state = State {
            members: vec![
                worker("w1", Membership::Draining),
                worker("w2", Membership::Serving),
            ],
            machines: vec![
                machine("m1", "w1", Phase::Running, Some("w2")),
                machine("m2", "w1", Phase::Paused, None),
                machine("m3", "w1", Phase::Running, None),
                machine("m4", "w1", Phase::Stopped, None),
                machine("m5", "w2", Phase::Running, None),
            ],
            ..Default::default()
        };
        assert_eq!(
            wanted_moves(&state),
            [(String::from("m2"), String::from("w1"))]
        );
    }
}
