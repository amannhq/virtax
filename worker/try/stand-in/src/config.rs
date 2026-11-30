use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::names::NodeName;
use crate::record::Stretch;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub node: NodeName,
    pub record: PathBuf,
    pub control: PathBuf,
    pub link: PathBuf,
    pub blocks: PathBuf,
    pub vmm: PathBuf,
    pub kernel: PathBuf,
    pub work: PathBuf,
    pub prefix: String,
    pub new: New,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct New {
    pub segment: u64,
    pub pools: Vec<Stretch>,
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        Ok(toml::from_str(&std::fs::read_to_string(path)?)?)
    }
}
