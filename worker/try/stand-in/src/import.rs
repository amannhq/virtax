use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use serde::Deserialize;
use virtax_storage::engine;

use crate::cluster::Cluster;
use crate::names::*;
use crate::record::{AnyLayer, Change, LayerIs, Placed, Record};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub paths: Vec<std::net::SocketAddr>,
    pub subsystem: String,
    pub host_nqn: String,
    pub host_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Reach {
    Namespace { nguid: String },
    File { file: PathBuf, size: u64 },
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pools {
    pub target: Option<Target>,
    #[serde(default)]
    pub volumes: std::collections::BTreeMap<PoolVolumeName, Reach>,
}

pub struct RecordCluster(pub Arc<Cluster>);

fn disk_layer(layer: &engine::AnyLayer) -> AnyLayer {
    match layer {
        engine::AnyLayer::Disk(name) => AnyLayer::Disk(name.as_str().into()),
        engine::AnyLayer::Memory(name) => AnyLayer::Memory(name.as_str().into()),
    }
}

fn engine_layer(layer: &AnyLayer) -> anyhow::Result<engine::AnyLayer> {
    Ok(match layer {
        AnyLayer::Disk(name) => engine::AnyLayer::Disk(name.0.as_str().into()),
        AnyLayer::Memory(name) => engine::AnyLayer::Memory(name.0.as_str().try_into()?),
    })
}

fn engine_segment(
    placed: &Placed,
    layer: &AnyLayer,
    sealed: bool,
) -> anyhow::Result<engine::Segment> {
    let layer = engine_layer(layer)?;
    Ok(engine::Segment {
        on: placed.on.0.as_str().into(),
        at: placed.at,
        usage: match sealed {
            true => engine::Use::Sealed { layer },
            false => engine::Use::Held {
                by: placed.by.0.as_str().into(),
                layer,
            },
        },
    })
}

fn engine_volume(
    record: &Record,
    name: &engine::VolumeName,
) -> anyhow::Result<Option<(engine::Volume, Vec<engine::Segment>)>> {
    let Some(volume) = record.volumes.get(&VolumeName::from(name.as_str())) else {
        return Ok(None);
    };
    let mut segments = Vec::new();
    for layer in volume.chain() {
        if let Some(found) = record.layers.get(layer) {
            for placed in &found.segments {
                segments.push(engine_segment(
                    placed,
                    &AnyLayer::Disk(layer.clone()),
                    found.is_whole(),
                )?);
            }
        }
    }
    Ok(Some((
        engine::Volume {
            name: name.clone(),
            size: volume.size,
            chain: engine::Chain {
                frozen: volume
                    .frozen
                    .iter()
                    .map(|layer| layer.0.as_str().into())
                    .collect(),
                live: volume.live.as_ref().map(|layer| layer.0.as_str().into()),
            },
            open: volume.open.as_ref().map(|node| node.0.as_str().into()),
        },
        segments,
    )))
}

impl engine::Cluster for RecordCluster {
    fn volume(
        &self,
        volume: &engine::VolumeName,
    ) -> Result<(engine::Volume, Vec<engine::Segment>), engine::Asking<engine::NoSuchVolume>> {
        match self.0.read(|record| engine_volume(record, volume)) {
            Ok(Some(found)) => Ok(found),
            Ok(None) => Err(engine::Asking::No(engine::NoSuchVolume {
                volume: volume.clone(),
            })),
            Err(error) => Err(engine::Asking::Unanswered(format!("{error:#}"))),
        }
    }

    fn segment(
        &self,
        layer: engine::AnyLayer,
    ) -> Result<engine::Segment, engine::Asking<engine::PoolFull>> {
        let wanted = disk_layer(&layer);
        let node = self.0.node.clone();
        match self.0.change(|record| record.grant(&wanted, &node)) {
            Ok(Ok(placed)) => engine_segment(&placed, &wanted, false)
                .map_err(|error| engine::Asking::Unanswered(format!("{error:#}"))),
            Ok(Err(refused)) => {
                tracing::warn!(layer = %wanted, %refused, "no segment granted");
                Err(engine::Asking::No(engine::PoolFull))
            }
            Err(error) => Err(engine::Asking::Unanswered(format!("{error:#}"))),
        }
    }

    fn layer(
        &self,
        layer: &engine::MemoryLayerName,
    ) -> Result<Vec<engine::Segment>, engine::Asking<engine::NoSuchLayer>> {
        let name = MemoryLayerName::from(layer.as_str());
        let found = self.0.read(|record| {
            record.memory.get(&name).map(|held| {
                held.segments
                    .iter()
                    .map(|placed| {
                        engine_segment(placed, &AnyLayer::Memory(name.clone()), held.whole)
                    })
                    .collect::<anyhow::Result<Vec<_>>>()
            })
        });
        match found {
            Some(Ok(segments)) => Ok(segments),
            Some(Err(error)) => Err(engine::Asking::Unanswered(format!("{error:#}"))),
            None => Err(engine::Asking::No(engine::NoSuchLayer {
                layer: layer.clone(),
            })),
        }
    }

    fn tell(&self, told: engine::Told) {
        let change = match told {
            engine::Told::Frozen { volume, live } => Change::Frozen {
                volume: volume.as_str().into(),
                live: live.as_str().into(),
            },
            engine::Told::Pushed { layer, through } => Change::Pushed {
                layer: layer.as_str().into(),
                through,
            },
            engine::Told::Whole(layer) => Change::Whole(disk_layer(&layer)),
            engine::Told::Here(layer) => Change::Here(layer.as_str().into()),
        };
        self.0.told(&change);
    }
}

pub fn pools(pools: &Pools) -> anyhow::Result<HashMap<engine::PoolName, Arc<dyn engine::PoolIo>>> {
    pools
        .volumes
        .iter()
        .map(|(name, reach)| {
            let reached: Arc<dyn engine::PoolIo> = match reach {
                Reach::File { file, size } => Arc::new(
                    engine::FilePool::create(file, *size, 512)
                        .with_context(|| format!("pool volume {name} at {}", file.display()))?,
                ),
                Reach::Namespace { nguid } => {
                    anyhow::bail!(
                        "pool volume {name} ({nguid}) needs the pool client, which is not here yet"
                    )
                }
            };
            Ok((name.0.as_str().into(), reached))
        })
        .collect()
}

pub fn import(
    cluster: &Arc<Cluster>,
    pools: &Pools,
    local: &Path,
    layer: &LayerName,
    file: &Path,
) -> anyhow::Result<u64> {
    cluster.change(|record| record.add_frozen(layer.clone()))??;
    std::fs::create_dir_all(local)?;
    let engine = engine::Engine::new(engine::EngineConfig {
        node: cluster.node.0.as_str().into(),
        local: local.to_owned(),
        pools: self::pools(pools)?,
        chunk: engine::CHUNK,
        segment: engine::SEGMENT,
        cluster: Arc::new(RecordCluster(cluster.clone())),
    })?;
    let imported = engine.import(&layer.0.as_str().into(), file)?;
    engine.settle();
    cluster.change(|record| {
        if let Some(found) = record.layers.get_mut(layer) {
            found.is = LayerIs::Frozen { whole: true };
        }
    })?;
    Ok(imported.size)
}
