//! Which rules the cluster applies changes by, and how far they can be
//! raised: the spec's upgrade.

use crate::proto::{self, Applies};

/// A node that holds a raise back, with what its build applies when it has
/// said; one that is down has not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub node: String,
    pub applies: Option<Applies>,
}

/// A raise some node's build is ready for and others hold back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raise {
    pub to: u32,
    pub waits_for: Vec<Waiting>,
}

fn can(applies: Option<Applies>, rules: u32) -> bool {
    applies.is_some_and(|applies| applies.from <= rules && rules <= applies.to)
}

/// What every node has said its build applies, by name: each control node
/// from `controls`, and each member that is alive; a member that is down has
/// not said, and holds a raise back.
fn said<'a>(state: &'a proto::State, controls: &'a [String]) -> Vec<(String, Option<Applies>)> {
    let members = state.members.iter().filter_map(|member| {
        let name = match member.node.as_ref()?.kind.as_ref()? {
            proto::learner::Kind::Worker(worker) => worker.name.clone(),
            proto::learner::Kind::Ingress(ingress) => ingress.name.clone(),
        };
        let alive = member.health() == proto::Health::Alive;
        Some((name, member.applies.filter(|_| alive)))
    });
    controls
        .iter()
        .map(|name| (name.clone(), state.control_applies.get(name).copied()))
        .chain(members)
        .collect()
}

/// The newest rules some node's build applies, when they are newer than the
/// agreed ones and some node holds a raise to them back: none when no node
/// applies newer rules, or every node can follow.
pub fn raise(state: &proto::State, controls: &[String]) -> Option<Raise> {
    let nodes = said(state, controls);
    let to = nodes
        .iter()
        .filter_map(|(_, applies)| applies.map(|applies| applies.to))
        .max()?;
    if to <= crate::rules_of(state) {
        return None;
    }
    let waits_for: Vec<Waiting> = nodes
        .into_iter()
        .filter(|(_, applies)| !can(*applies, to))
        .map(|(node, applies)| Waiting { node, applies })
        .collect();
    (!waits_for.is_empty()).then_some(Raise { to, waits_for })
}

/// The newest rules every node can apply, when they are newer than the
/// agreed ones: what the cluster's rules may be raised to now.
pub fn raisable(state: &proto::State, controls: &[String]) -> Option<u32> {
    let agreed = crate::rules_of(state);
    let nodes = said(state, controls);
    let newest = nodes
        .iter()
        .map(|(_, applies)| applies.map(|applies| applies.to))
        .min()??;
    (newest > agreed && nodes.iter().all(|(_, applies)| can(*applies, newest))).then_some(newest)
}

/// Whether every node that runs, each control node and each member that is
/// alive, has said it runs `build`. Only then may a change carry what only
/// this build knows: a node of another build would apply it without that
/// part, and its copy of the state would differ from the others for good.
pub fn all_run(state: &proto::State, build: &str) -> bool {
    state
        .members
        .iter()
        .filter(|member| member.health() == proto::Health::Alive)
        .all(|member| member.build.as_deref() == Some(build))
        && state.control_builds.values().all(|theirs| theirs == build)
}

/// Whether every node the state knows can apply `rules`, judged from the
/// state alone, as each node does when it applies a raise: every control node
/// that said its build, and every member, by what it last said. A node that
/// has not said what its build applies holds the raise back.
pub fn all_can(state: &proto::State, rules: u32) -> bool {
    let members = state
        .members
        .iter()
        .all(|member| can(member.applies, rules));
    let controls = state
        .control_builds
        .keys()
        .all(|name| can(state.control_applies.get(name).copied(), rules));
    members && controls
}

#[cfg(test)]
mod tests;
