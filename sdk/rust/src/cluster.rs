//! The cluster as a whole: which build it runs, and which rules it applies changes by.

use virtax_client::api::cluster as api;

use crate::Error;
use crate::client::Client;

/// The rules a build can apply changes by: every one from `from`, the oldest it still knows, to `to`, the newest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Applies {
    /// The oldest rules it still knows.
    pub from: u32,
    /// The newest rules it knows.
    pub to: u32,
}

/// A node that holds a raise of the rules back.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Waiting {
    /// The node, by name.
    pub node: String,
    /// What its build applies; none when the node has not said, as one that is down has not.
    pub applies: Option<Applies>,
}

/// A raise of the rules that some node's build is ready for and others hold back.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Raise {
    /// The newest rules that the build of some node applies.
    pub to: u32,
    /// The nodes that cannot apply those rules, or have not said that they can; none when every node can.
    pub waits_for: Vec<Waiting>,
    /// When the leader raises the rules: there once no node holds the raise back.
    pub due: Option<std::time::SystemTime>,
}

/// Which build the cluster runs, and which rules it applies changes by.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Version {
    /// The build of the control node that answered.
    pub build: String,
    /// The nodes that run another build, by name; none when all run the same.
    pub differing: Vec<String>,
    /// The rules the cluster applies changes by now.
    pub rules: u32,
    /// There while some node's build applies newer rules than the agreed ones: with the nodes that hold the raise
    /// back, or, when none does, with when it is due.
    pub raise: Option<Raise>,
}

fn applies(wire: virtax_cluster_proto::Applies) -> Applies {
    Applies {
        from: wire.from,
        to: wire.to,
    }
}

impl Version {
    pub(crate) fn from_wire(answer: api::VersionAnswer) -> Self {
        Self {
            build: answer.build,
            differing: answer.differing,
            rules: answer.rules.max(1),
            raise: answer.raise.map(|raise| Raise {
                to: raise.to,
                waits_for: raise
                    .waits_for
                    .into_iter()
                    .map(|one| Waiting {
                        node: one.node,
                        applies: one.applies.map(applies),
                    })
                    .collect(),
                due: crate::wire::time(raise.due.as_ref()),
            }),
        }
    }
}

impl Client {
    /// Which build the cluster runs, and which rules it applies changes by, with what holds a raise back.
    pub async fn version(&self) -> Result<Version, Error> {
        let answer = self
            .services
            .cluster
            .clone()
            .version(api::VersionRequest {})
            .await?;
        Ok(Version::from_wire(answer.into_inner()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_from_before_the_rules_is_at_the_first_and_a_raise_names_who_holds_it_back() {
        let old = Version::from_wire(api::VersionAnswer {
            build: String::from("b"),
            ..Default::default()
        });
        assert_eq!((old.rules, old.raise), (1, None));
        let raising = Version::from_wire(api::VersionAnswer {
            build: String::from("b"),
            differing: vec![String::from("w1")],
            rules: 1,
            raise: Some(api::Raise {
                to: 2,
                waits_for: vec![
                    api::RaiseWaitsFor {
                        node: String::from("w1"),
                        applies: Some(virtax_cluster_proto::Applies { from: 1, to: 1 }),
                    },
                    api::RaiseWaitsFor {
                        node: String::from("w2"),
                        applies: None,
                    },
                ],
                due: None,
            }),
        });
        assert_eq!(
            raising.raise,
            Some(Raise {
                to: 2,
                waits_for: vec![
                    Waiting {
                        node: String::from("w1"),
                        applies: Some(Applies { from: 1, to: 1 }),
                    },
                    Waiting {
                        node: String::from("w2"),
                        applies: None,
                    },
                ],
                due: None,
            })
        );
    }
}
