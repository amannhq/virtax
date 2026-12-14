use std::time::SystemTime;

use virtax_cluster::proto::{Member, learner};
use virtax_cluster::state::{Disks, Machines, Members, Networks, Points, State};
use virtax_control_api::license::Feature;
use virtax_control_api::usage_reports::{
    NodeKind, NodeSize, ReportLicense, UsageReport, report_license,
};
use virtax_license::{ClusterId, Licensed};

pub const FORMAT: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Made {
    pub release: &'static str,
    pub commit: &'static str,
}

#[cfg_attr(test, allow(dead_code))]
pub const THIS: Made = Made {
    release: match option_env!("VIRTAX_RELEASE") {
        Some(release) => release,
        None => "0.0.0",
    },
    commit: match option_env!("VIRTAX_COMMIT") {
        Some(commit) => commit,
        None => "unknown",
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sized {
    pub cpus: Option<u32>,
    pub memory: Option<u64>,
}

pub struct Known<'a> {
    pub cluster: &'a ClusterId,
    pub licensed: &'a Licensed,
    pub controls: &'a [Sized],
}

pub fn next(state: &State, known: &Known<'_>, made: Made, now: SystemTime) -> UsageReport {
    let members: Vec<(NodeKind, &Member)> = state
        .table::<Members>()
        .in_order()
        .filter_map(|member| kind_of(member).map(|kind| (kind, member)))
        .collect();
    let workers = || {
        members
            .iter()
            .filter(|(kind, _)| *kind == NodeKind::Worker)
            .map(|(_, member)| *member)
    };
    let mut nodes: Vec<NodeSize> = known
        .controls
        .iter()
        .map(|sized| NodeSize {
            kind: NodeKind::Control.into(),
            cpus: sized.cpus,
            memory: sized.memory,
        })
        .chain(members.iter().map(|(kind, member)| NodeSize {
            kind: (*kind).into(),
            cpus: member.cpus,
            memory: member.memory_total,
        }))
        .collect();
    nodes.sort_by_key(|node| (node.kind, node.cpus, node.memory));
    let shapes = || {
        state
            .table::<Machines>()
            .in_order()
            .filter_map(|machine| machine.shape.as_ref())
    };
    UsageReport {
        format: FORMAT,
        cluster: known.cluster.to_string(),
        release: made.release.to_owned(),
        commit: made.commit.to_owned(),
        sent: Some(now.into()),
        license: Some(license(known.licensed)),
        nodes,
        controls: count(known.controls.len()),
        workers: count(workers().count()),
        ingress: count(
            members
                .iter()
                .filter(|(kind, _)| *kind == NodeKind::Ingress)
                .count(),
        ),
        worker_cpus: workers()
            .filter_map(|member| member.cpus)
            .map(u64::from)
            .fold(0, u64::saturating_add),
        worker_memory: workers()
            .filter_map(|member| member.memory_total)
            .fold(0, u64::saturating_add),
        machines: count(state.table::<Machines>().len()),
        machine_cpus: shapes()
            .map(|shape| u64::from(shape.cpus))
            .fold(0, u64::saturating_add),
        machine_memory: shapes()
            .map(|shape| shape.memory)
            .fold(0, u64::saturating_add),
        disks: count(state.table::<Disks>().len()),
        networks: count(state.table::<Networks>().len()),
        points: count(state.table::<Points>().len()),
    }
}

fn kind_of(member: &Member) -> Option<NodeKind> {
    match member.node.as_ref()?.kind.as_ref()? {
        learner::Kind::Worker(_) => Some(NodeKind::Worker),
        learner::Kind::Ingress(_) => Some(NodeKind::Ingress),
    }
}

fn count(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

pub fn license(licensed: &Licensed) -> ReportLicense {
    use report_license::{Held, State as Stands, Unheld};
    let held = |license: &virtax_license::License| Held {
        id: license.id.to_string(),
        licensee: license.licensee.clone(),
        features: license
            .features
            .iter()
            .map(|feature| i32::from(feature_of(*feature)))
            .collect(),
    };
    let state = match licensed {
        Licensed::None => Stands::None(Unheld {}),
        Licensed::Rejected(_) => Stands::Rejected(Unheld {}),
        Licensed::Valid(license) => Stands::Valid(held(license)),
        Licensed::ExpiringSoon(license) => Stands::ExpiringSoon(held(license)),
        Licensed::Grace(license) => Stands::Grace(held(license)),
        Licensed::Expired(license) => Stands::Expired(held(license)),
    };
    ReportLicense { state: Some(state) }
}

const fn feature_of(feature: virtax_license::Feature) -> Feature {
    match feature {
        virtax_license::Feature::UsageReportsOptOut => Feature::UsageReportsOptOut,
    }
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
