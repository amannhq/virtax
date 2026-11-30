use std::collections::HashMap;
use std::sync::Arc;

use crate::config::{PoolSource, Target};
use crate::engine::{FilePool, PoolIo, PoolName};

const FILE_BLOCK: u32 = 4096;

#[derive(Debug, thiserror::Error)]
pub enum PoolsError {
    #[error("cannot open the pool volume {name} in the file {path}")]
    File {
        name: String,
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot reach the pool volume {name}: {reason}")]
    Namespace { name: String, reason: String },
}

pub fn open(
    pools: &std::collections::BTreeMap<String, PoolSource>,
) -> Result<HashMap<PoolName, Arc<dyn PoolIo>>, PoolsError> {
    pools
        .iter()
        .map(|(name, source)| {
            let opened: Arc<dyn PoolIo> = match source {
                PoolSource::File { path, size } => {
                    Arc::new(FilePool::create(path, *size, FILE_BLOCK).map_err(|source| {
                        PoolsError::File {
                            name: name.clone(),
                            path: path.display().to_string(),
                            source,
                        }
                    })?)
                }
                PoolSource::Namespace { target, nguid } => Arc::new(
                    virtax_pool::PoolVolume::connect(&namespace(target, nguid.0)).map_err(
                        |error| PoolsError::Namespace {
                            name: name.clone(),
                            reason: error.to_string(),
                        },
                    )?,
                ),
            };
            tracing::info!(pool = %name, size = opened.size(), "pool volume");
            Ok((PoolName::from(name.as_str()), opened))
        })
        .collect()
}

fn namespace(target: &Target, nguid: [u8; 16]) -> virtax_pool::Config {
    virtax_pool::Config {
        target: virtax_pool::Target {
            paths: target.paths.clone(),
            subsystem: target.subsystem.clone(),
            host_nqn: target.host_nqn.clone(),
            host_id: target.host_id.0,
        },
        nguid,
        connections: target.connections,
        timeout: target.timeout,
    }
}
