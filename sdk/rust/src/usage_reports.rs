//! The usage reports the cluster sends boxd: counts and sizes alone, one an hour, and whether they are sent.

use std::time::SystemTime;

use virtax_client::api::usage_reports as api;

use crate::Error;
use crate::client::Client;
use crate::ids::{ClusterId, LicenseId};
use crate::license::{Feature, Standing};
use crate::units::Bytes;
use crate::wire;

/// Whether the cluster sends its reports, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Because {
    /// They are sent: the configuration does not turn them off.
    NotTurnedOff,
    /// They are sent: the configuration turns them off, which takes a license that allows it, and there is none.
    NoOptOut,
    /// They are not sent: the configuration turns them off, and the cluster's license allows it.
    TurnedOff,
    /// They are not sent yet: the cluster has no id.
    NoClusterId,
}

impl Because {
    /// The reason's name, such as `no-opt-out`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::NotTurnedOff => "not-turned-off",
            Self::NoOptOut => "no-opt-out",
            Self::TurnedOff => "turned-off",
            Self::NoClusterId => "no-cluster-id",
        }
    }

    /// The words a person is told.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::NotTurnedOff => {
                "Reports are sent. The cluster's configuration does not turn them off."
            }
            Self::NoOptOut => {
                "Reports are sent. The configuration turns them off, which takes a license that allows it, and the cluster has none."
            }
            Self::TurnedOff => {
                "Reports are not sent. The configuration turns them off, and the cluster's license allows it."
            }
            Self::NoClusterId => {
                "Reports are not sent yet. The cluster is given its id once all its nodes run a version that knows it."
            }
        }
    }

    fn from_wire(because: i32) -> Result<Self, Error> {
        Ok(
            match api::Because::try_from(because).map_err(|_| wire::left_out("because"))? {
                api::Because::NotTurnedOff => Self::NotTurnedOff,
                api::Because::NoOptOut => Self::NoOptOut,
                api::Because::TurnedOff => Self::TurnedOff,
                api::Because::NoClusterId => Self::NoClusterId,
            },
        )
    }
}

/// Which kind of node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NodeKind {
    /// A control node.
    Control,
    /// A worker.
    Worker,
    /// An ingress node.
    Ingress,
}

impl NodeKind {
    /// The kind's name, such as `worker`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::Worker => "worker",
            Self::Ingress => "ingress",
        }
    }
}

/// One node of the cluster in a report: its kind, and its host's size as far as it has said. Never its name or its
/// address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NodeSize {
    /// Which kind of node.
    pub kind: NodeKind,
    /// How many processors its host has, once it has said.
    pub cpus: Option<u32>,
    /// How much memory its host has, once it has said.
    pub memory: Option<Bytes>,
}

/// How the cluster stands with its license in a report.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReportLicense {
    /// No license is installed.
    None,
    /// A license is installed, and the sending node's build does not take it.
    Rejected,
    /// A license is installed and taken.
    Held {
        /// How it stands.
        standing: Standing,
        /// Its id.
        id: LicenseId,
        /// Whom boxd gave it to: the one name a report ever holds.
        licensee: String,
        /// The features it names that the sending node's build knows.
        features: Vec<Feature>,
    },
}

impl ReportLicense {
    /// The state's name: `none`, `valid`, `expiring-soon`, `grace`, `expired` or `rejected`.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Rejected => "rejected",
            Self::Held { standing, .. } => standing.name(),
        }
    }

    fn from_wire(license: api::ReportLicense) -> Result<Self, Error> {
        use api::report_license::State;
        let held = |standing, held: api::report_license::Held| Self::Held {
            standing,
            id: held.id.into(),
            licensee: held.licensee,
            features: held
                .features
                .into_iter()
                .filter_map(Feature::from_wire)
                .collect(),
        };
        Ok(
            match license
                .state
                .ok_or_else(|| wire::left_out("license.state"))?
            {
                State::None(_) => Self::None,
                State::Rejected(_) => Self::Rejected,
                State::Valid(it) => held(Standing::Valid, it),
                State::ExpiringSoon(it) => held(Standing::ExpiringSoon, it),
                State::Grace(it) => held(Standing::Grace, it),
                State::Expired(it) => held(Standing::Expired, it),
            },
        )
    }
}

/// One usage report: exactly these fields and nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UsageReport {
    /// Which form of report this is.
    pub format: u32,
    /// The cluster's id.
    pub cluster: ClusterId,
    /// The release the sending control node came from.
    pub release: String,
    /// The commit it was built from.
    pub commit: String,
    /// When it is sent.
    pub sent: Option<SystemTime>,
    /// How the cluster stands with its license.
    pub license: ReportLicense,
    /// Every node, by kind, then processors, then memory.
    pub nodes: Vec<NodeSize>,
    /// How many control nodes the configuration names.
    pub controls: u32,
    /// How many workers are members.
    pub workers: u32,
    /// How many ingress nodes are members.
    pub ingress: u32,
    /// The processors of all workers together, as far as they have said.
    pub worker_cpus: u64,
    /// The memory of all workers together, as far as they have said.
    pub worker_memory: Bytes,
    /// How many machines there are, in any phase.
    pub machines: u32,
    /// The processors given to all machines together.
    pub machine_cpus: u64,
    /// The memory given to all machines together.
    pub machine_memory: Bytes,
    /// How many disks there are.
    pub disks: u32,
    /// How many networks there are.
    pub networks: u32,
    /// How many points callers have.
    pub points: u32,
}

impl UsageReport {
    fn from_wire(report: api::UsageReport) -> Result<Self, Error> {
        let nodes = report
            .nodes
            .into_iter()
            .map(|node| {
                let kind = match api::NodeKind::try_from(node.kind)
                    .map_err(|_| wire::left_out("nodes.kind"))?
                {
                    api::NodeKind::Control => NodeKind::Control,
                    api::NodeKind::Worker => NodeKind::Worker,
                    api::NodeKind::Ingress => NodeKind::Ingress,
                };
                Ok(NodeSize {
                    kind,
                    cpus: node.cpus,
                    memory: node.memory.map(Bytes::new),
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Self {
            format: report.format,
            cluster: report.cluster.into(),
            release: report.release,
            commit: report.commit,
            sent: wire::time(report.sent.as_ref()),
            license: ReportLicense::from_wire(
                report.license.ok_or_else(|| wire::left_out("license"))?,
            )?,
            nodes,
            controls: report.controls,
            workers: report.workers,
            ingress: report.ingress,
            worker_cpus: report.worker_cpus,
            worker_memory: Bytes::new(report.worker_memory),
            machines: report.machines,
            machine_cpus: report.machine_cpus,
            machine_memory: Bytes::new(report.machine_memory),
            disks: report.disks,
            networks: report.networks,
            points: report.points,
        })
    }
}

/// Whether the cluster sends its usage reports and why, when the leader last sent one, and the report as it would
/// be sent now.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Reporting {
    /// Whether the cluster sends its reports now.
    pub sent: bool,
    /// Why.
    pub because: Because,
    /// When the leading control node last sent a report the receiver took; none since it began to lead.
    pub last: Option<SystemTime>,
    /// The report exactly as it would be sent now; none only while the cluster has no id.
    pub next: Option<UsageReport>,
}

impl Reporting {
    pub(crate) fn from_wire(reporting: api::Reporting) -> Result<Self, Error> {
        Ok(Self {
            sent: reporting.sent,
            because: Because::from_wire(reporting.because)?,
            last: wire::time(reporting.last.as_ref()),
            next: reporting.next.map(UsageReport::from_wire).transpose()?,
        })
    }
}

impl Client {
    /// The usage reports the cluster sends boxd.
    #[must_use]
    pub fn usage_reports(&self) -> UsageReports {
        UsageReports {
            client: self.clone(),
        }
    }
}

/// The usage reports the cluster sends boxd: [`Client::usage_reports`].
#[derive(Clone, Debug)]
pub struct UsageReports {
    client: Client,
}

impl UsageReports {
    /// Whether the cluster sends its reports and why, when the leader last sent one, and the report as it would be
    /// sent now. It changes nothing and sends nothing.
    pub async fn get(&self) -> Result<Reporting, Error> {
        let reporting = self
            .client
            .services
            .usage_reports
            .clone()
            .get(api::GetRequest {})
            .await?;
        Reporting::from_wire(reporting.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reporting_reads_with_its_report() {
        let reporting = Reporting::from_wire(api::Reporting {
            sent: true,
            because: api::Because::NoOptOut.into(),
            last: None,
            next: Some(api::UsageReport {
                format: 1,
                cluster: String::from("00112233445566778899aabbccddeeff"),
                license: Some(api::ReportLicense {
                    state: Some(api::report_license::State::None(
                        api::report_license::Unheld {},
                    )),
                }),
                nodes: vec![api::NodeSize {
                    kind: api::NodeKind::Worker.into(),
                    cpus: Some(8),
                    memory: None,
                }],
                workers: 1,
                worker_cpus: 8,
                ..Default::default()
            }),
        })
        .expect("it reads");
        assert_eq!(reporting.because, Because::NoOptOut);
        let next = reporting.next.expect("a report");
        assert_eq!(next.license, ReportLicense::None);
        assert_eq!(
            next.nodes,
            [NodeSize {
                kind: NodeKind::Worker,
                cpus: Some(8),
                memory: None
            }]
        );
    }
}

#[cfg(all(test, feature = "serde"))]
mod as_the_api_writes {
    use virtax_client::api::license as wire_license;

    use super::*;
    use crate::license::LicenseSeen;

    fn same<W: prost::Message, T: serde::Serialize>(wire: &W, name: &str, ours: &T) {
        assert_eq!(
            serde_json::to_value(ours).expect("json"),
            virtax_client::shape::answer(wire, name)
        );
    }

    #[test]
    fn a_reporting_is_the_json_the_api_gives() {
        let wire = api::Reporting {
            sent: false,
            because: api::Because::TurnedOff.into(),
            last: Some(prost_types::Timestamp {
                seconds: 1_797_210_000,
                nanos: 0,
            }),
            next: Some(api::UsageReport {
                format: 1,
                cluster: String::from("00112233445566778899aabbccddeeff"),
                release: String::from("0.1.10"),
                commit: String::from("abc"),
                sent: Some(prost_types::Timestamp {
                    seconds: 1_797_213_600,
                    nanos: 0,
                }),
                license: Some(api::ReportLicense {
                    state: Some(api::report_license::State::ExpiringSoon(
                        api::report_license::Held {
                            id: String::from("000102030405060708090a0b0c0d0e0f"),
                            licensee: String::from("Example-Ltd"),
                            features: vec![wire_license::Feature::UsageReportsOptOut.into()],
                        },
                    )),
                }),
                nodes: vec![
                    api::NodeSize {
                        kind: api::NodeKind::Control.into(),
                        cpus: None,
                        memory: None,
                    },
                    api::NodeSize {
                        kind: api::NodeKind::Ingress.into(),
                        cpus: Some(4),
                        memory: Some(8 << 30),
                    },
                ],
                controls: 1,
                workers: 0,
                ingress: 1,
                worker_cpus: 0,
                worker_memory: 0,
                machines: 2,
                machine_cpus: 4,
                machine_memory: 1 << 30,
                disks: 3,
                networks: 1,
                points: 0,
            }),
        };
        let ours = Reporting::from_wire(wire.clone()).expect("it reads");
        same(&wire, "virtax.control.usage_reports.Reporting", &ours);
    }

    #[test]
    fn a_license_seen_is_the_json_the_api_gives() {
        let held = wire_license::LicenseSeen {
            cluster: Some(String::from("00112233445566778899aabbccddeeff")),
            state: Some(wire_license::license_seen::State::Valid(
                wire_license::license_seen::Held {
                    license: Some(wire_license::LicenseNamed {
                        id: String::from("000102030405060708090a0b0c0d0e0f"),
                        licensee: String::from("Example-Ltd"),
                        issued: Some(prost_types::Timestamp {
                            seconds: 1_797_206_400,
                            nanos: 0,
                        }),
                        expires: Some(prost_types::Timestamp {
                            seconds: 4_102_531_199,
                            nanos: 0,
                        }),
                        grace: 30,
                        terms: Some(wire_license::Terms::Commercial.into()),
                        cluster: Some(String::from("00112233445566778899aabbccddeeff")),
                        features: vec![wire_license::Feature::UsageReportsOptOut.into()],
                    }),
                },
            )),
        };
        let rejected = wire_license::LicenseSeen {
            cluster: None,
            state: Some(wire_license::license_seen::State::Rejected(
                wire_license::license_seen::Refused {
                    why: wire_license::Rejection::BadDates.into(),
                },
            )),
        };
        let none = wire_license::LicenseSeen {
            cluster: None,
            state: Some(wire_license::license_seen::State::None(
                wire_license::license_seen::Unheld {},
            )),
        };
        for wire in [held, rejected, none] {
            let ours = LicenseSeen::from_wire(wire.clone()).expect("it reads");
            same(&wire, "virtax.control.license.LicenseSeen", &ours);
        }
    }
}
