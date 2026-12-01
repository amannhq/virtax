use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Deserialize;
use virtax_cluster::Configuration;

pub const SPARE: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerConfig {
    #[serde(default = "spare")]
    pub spare: usize,
}

fn spare() -> usize {
    SPARE
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self { spare: SPARE }
    }
}

#[derive(Debug, Clone)]
pub struct Loaded {
    pub node: Configuration,
    pub worker: WorkerConfig,
}

const ADDED: [&str; 1] = ["spare"];

impl Loaded {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("cannot parse {}", path.display()))
    }

    fn parse(text: &str) -> anyhow::Result<Self> {
        let mut table: toml::Table = toml::from_str(text)?;
        let mut added = toml::Table::new();
        if let Some(toml::Value::Table(own)) = table.get_mut("own") {
            for name in ADDED {
                if let Some(value) = own.remove(name) {
                    added.insert(name.to_owned(), value);
                }
            }
        }
        Ok(Self {
            node: Configuration::deserialize(toml::Value::Table(table))?,
            worker: WorkerConfig::deserialize(toml::Value::Table(added))?,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub vmm: PathBuf,
    pub vmms: PathBuf,
    pub blocks: PathBuf,
    pub held: PathBuf,
    pub taps: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE: &str = r#"
        [common]
        controls = [{ name = "ctl-0", at = "10.0.0.1" }]

        [own]
        name = "worker-0"
        at = "10.0.0.2"
    "#;

    #[test]
    fn a_worker_keeps_two_spare_vmms_unless_its_own_part_says_otherwise() {
        let loaded = Loaded::parse(NODE).unwrap();
        assert_eq!(loaded.worker.spare, 2);
        assert_eq!(loaded.node.own.name.as_str(), "worker-0");
        let told = Loaded::parse(&format!("{NODE}spare = 5\n")).unwrap();
        assert_eq!(told.worker.spare, 5);
    }

    #[test]
    fn what_neither_the_node_nor_the_worker_knows_is_refused() {
        assert!(Loaded::parse(&format!("{NODE}spares = 5\n")).is_err());
        assert!(Loaded::parse(&format!("{NODE}spare = \"two\"\n")).is_err());
    }
}
