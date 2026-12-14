//! The failures the installer names as the spec does, printed as a problem:
//! `error: ` and the reason, then each detail on a line of its own.

use std::io::IsTerminal;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lack {
    SealingKey,
    NodeKey,
    Authority,
}

impl Lack {
    pub fn word(self) -> &'static str {
        match self {
            Self::SealingKey => "sealing-key",
            Self::NodeKey => "node-key",
            Self::Authority => "authority",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    StateNotWhole {
        state: PathBuf,
        lacks: Vec<Lack>,
    },
    NotThisCluster {
        nodes: Vec<String>,
    },
    NotTaken {
        why: virtax_license::Rejection,
    },
    RulesNotAgreed {
        needs: u32,
        agreed: u32,
        waits_for: Vec<String>,
    },
}

impl Failure {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::StateNotWhole { .. } => {
                "the installer's state lacks something it made for this cluster"
            }
            Self::NotThisCluster { .. } => "the state is not the one this cluster was made with",
            Self::NotTaken { .. } => "the text is not a license this cluster takes",
            Self::RulesNotAgreed { .. } => {
                "the cluster's nodes do not all run a build that can do this yet"
            }
        }
    }

    pub fn details(&self) -> Vec<(&'static str, String)> {
        match self {
            Self::StateNotWhole { state, lacks } => vec![
                ("state", state.display().to_string()),
                (
                    "lacks",
                    lacks
                        .iter()
                        .map(|lack| lack.word())
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
            ],
            Self::NotThisCluster { nodes } => vec![("nodes", nodes.join(", "))],
            Self::NotTaken { why } => vec![("why", why.name().to_owned())],
            Self::RulesNotAgreed {
                needs,
                agreed,
                waits_for,
            } => vec![
                ("needs", needs.to_string()),
                ("agreed", agreed.to_string()),
                ("waitsFor", waits_for.join(", ")),
            ],
        }
    }

    /// The exit of the failure's class: invalid 2, missing 3, conflict 4,
    /// unavailable 7.
    pub fn exit(&self) -> u8 {
        match self {
            Self::NotTaken { .. } => 2,
            Self::StateNotWhole { .. } => 3,
            Self::NotThisCluster { .. } => 4,
            Self::RulesNotAgreed { .. } => 7,
        }
    }

    pub fn problem(&self, styled: bool) -> String {
        let lead = match styled {
            true => "\x1b[1;31merror:\x1b[0m",
            false => "error:",
        };
        let mut text = format!("{lead} {}\n", self.reason());
        for (name, value) in self.details() {
            text.push_str(&format!("  {name}: {value}\n"));
        }
        text
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.reason())
    }
}

impl std::error::Error for Failure {}

/// Whether a problem on standard error is coloured: only on a terminal, and
/// not with NO_COLOR set.
pub fn styled() -> bool {
    std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}
