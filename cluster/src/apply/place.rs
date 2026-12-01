use std::cmp::Reverse;

use super::{Answer, Applied, Phase, Refusal, given, member_name, model, proto, worker_at};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Need {
    pub cpus: u32,
    pub memory: u64,
}

impl Need {
    pub fn of(shape: Option<&model::Shape>) -> Self {
        shape.map_or_else(Self::default, |shape| Self {
            cpus: shape.cpus,
            memory: shape.memory,
        })
    }
}

pub fn takes_machines(member: &proto::Member) -> bool {
    member.membership() == proto::Membership::Serving
        && member.health() == proto::Health::Alive
        && member
            .placement
            .is_none_or(|placement| placement == proto::Placement::Included as i32)
}

fn given_to(state: &proto::State, worker: &str) -> u64 {
    state
        .machines
        .iter()
        .filter(|machine| {
            let here = machine.on.as_deref() == Some(worker)
                && matches!(machine.wanted(), Phase::Running | Phase::Paused);
            here || machine.moving.as_deref() == Some(worker)
        })
        .filter_map(|machine| machine.shape.as_ref())
        .map(|shape| shape.memory)
        .fold(0, u64::saturating_add)
}

fn room(state: &proto::State, member: &proto::Member, need: Need) -> Option<Option<u64>> {
    let name = member_name(member)?;
    if !takes_machines(member) || member.cpus.is_some_and(|cpus| need.cpus > cpus) {
        return None;
    }
    let Some(total) = member.memory_total else {
        return Some(None);
    };
    let left = total
        .checked_sub(given_to(state, name))?
        .checked_sub(need.memory)?;
    Some(Some(left))
}

pub fn grows(state: &proto::State, worker: &str, cpus: u32, more: u64) -> Result<(), Refusal> {
    let at = worker_at(state, worker)?;
    let member = &state.members[at];
    let room = member.memory_total.is_none_or(|total| {
        total
            .checked_sub(given_to(state, worker))
            .is_some_and(|left| left >= more)
    });
    match room && member.cpus.is_none_or(|most| cpus <= most) {
        true => Ok(()),
        false => Err(model::NoRoom {}.into()),
    }
}

pub fn pick(state: &proto::State, need: Need, not: Option<&str>) -> Result<String, Refusal> {
    state
        .members
        .iter()
        .enumerate()
        .filter(|(_, member)| super::is_worker(member) && member_name(member) != not)
        .filter_map(|(at, member)| Some((at, room(state, member, need)?)))
        .max_by_key(|&(at, left)| (left.is_some(), left, Reverse(at)))
        .and_then(|(at, _)| member_name(&state.members[at]).map(String::from))
        .ok_or_else(|| model::NoRoom {}.into())
}

pub fn check(state: &proto::State, worker: &str, need: Need) -> Result<(), Refusal> {
    let at = worker_at(state, worker)?;
    match room(state, &state.members[at], need) {
        Some(_) => Ok(()),
        None => Err(model::NoRoom {}.into()),
    }
}

pub fn on(
    state: &proto::State,
    given: &str,
    need: Need,
    not: Option<&str>,
) -> Result<String, Refusal> {
    if given.is_empty() {
        return pick(state, need, not);
    }
    check(state, given, need)?;
    Ok(String::from(given))
}

pub fn capacity(state: &mut proto::State, change: proto::Capacity) -> Applied {
    given(&change.node, "the worker whose room is told")?;
    let at = worker_at(state, &change.node)?;
    let member = &mut state.members[at];
    member.cpus = (change.cpus != 0).then_some(change.cpus);
    member.memory_total = (change.memory_total != 0).then_some(change.memory_total);
    Ok(Answer::of(&*member))
}
