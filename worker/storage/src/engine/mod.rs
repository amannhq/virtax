mod cluster;
mod pool;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use cluster::{
    AnyLayer, Asking, Chain, Cluster, LayerName, MemoryLayerName, NoSuchLayer, NoSuchVolume,
    NodeName, PoolFull, PoolName, Segment, Told, Use, Volume, VolumeName,
};
pub use pool::{FilePool, PoolFailure, PoolIo, ReadDone, WriteDone};
pub use virtax_host_module::Pages;

pub const CHUNK: u64 = 16 << 20;
pub const SEGMENT: u64 = 64 << 20;
pub const SECTOR: u64 = 512;

pub struct EngineConfig {
    pub node: NodeName,
    pub local: PathBuf,
    pub pools: HashMap<PoolName, Arc<dyn PoolIo>>,
    pub chunk: u64,
    pub segment: u64,
    pub cluster: Arc<dyn Cluster>,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    NoSuchVolume(#[from] NoSuchVolume),
    #[error(transparent)]
    NoSuchLayer(#[from] NoSuchLayer),
    #[error(transparent)]
    PoolFull(#[from] PoolFull),
    #[error("the worker did not answer: {0}")]
    Unanswered(String),
    #[error("volume {0} is not warm here")]
    NotWarm(VolumeName),
    #[error("volume {volume} is open on {on}, not here")]
    OpenElsewhere { volume: VolumeName, on: NodeName },
    #[error("volume {0} has no live layer")]
    NoLiveLayer(VolumeName),
    #[error("{0} is not whole in the pool")]
    NotWhole(AnyLayer),
    #[error("no pool volume {0} is given to this worker")]
    NoSuchPool(PoolName),
    #[error("{0}")]
    Invalid(String),
    #[error("{0} in the pool is not readable: {1}")]
    Corrupt(AnyLayer, String),
    #[error(transparent)]
    Pool(#[from] PoolFailure),
    #[error("{what}: {source}")]
    Io {
        what: String,
        #[source]
        source: io::Error,
    },
    #[error("the engine has stopped")]
    Stopped,
}

impl<E> From<Asking<E>> for EngineError
where
    EngineError: From<E>,
{
    fn from(asking: Asking<E>) -> Self {
        match asking {
            Asking::No(no) => no.into(),
            Asking::Unanswered(why) => EngineError::Unanswered(why),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DiskError {
    #[error("{len} bytes at {at} are not whole sectors of 512")]
    Unaligned { at: u64, len: u64 },
    #[error("{len} bytes at {at} go past the end of the disk ({size})")]
    OutOfRange { at: u64, len: u64, size: u64 },
    #[error("volume {0} has no live layer and cannot be written")]
    ReadOnly(VolumeName),
    #[error("{what}: {source}")]
    Io {
        what: String,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Pool(#[from] PoolFailure),
    #[error("{0}")]
    Corrupt(String),
}

pub trait PageSource {
    fn pages(&self) -> Vec<Pages>;
    fn read(&self, from: u64, into: &mut [u8]) -> io::Result<()>;
}

pub trait PageSink {
    fn write(&self, from: u64, data: &[u8]) -> io::Result<()>;
    fn finish(&self) -> io::Result<()>;
}

pub struct Disk {
    volume: VolumeName,
    size: u64,
}

impl Disk {
    pub fn volume(&self) -> &VolumeName {
        &self.volume
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn read(&self, at: u64, into: &mut [u8]) -> Result<(), DiskError> {
        todo!("{at} {}", into.len())
    }

    pub fn write(&self, at: u64, data: &[u8]) -> Result<(), DiskError> {
        todo!("{at} {}", data.len())
    }

    pub fn write_zeroes(&self, at: u64, len: u64) -> Result<(), DiskError> {
        todo!("{at} {len}")
    }

    pub fn discard(&self, at: u64, len: u64) -> Result<(), DiskError> {
        self.write_zeroes(at, len)
    }

    pub fn flush(&self) -> Result<(), DiskError> {
        todo!()
    }
}

pub struct Imported {
    pub layer: LayerName,
    pub size: u64,
}

pub struct Engine {
    config: EngineConfig,
}

impl Engine {
    pub fn new(config: EngineConfig) -> Result<Arc<Engine>, EngineError> {
        Ok(Arc::new(Engine { config }))
    }

    pub fn warm(&self, volume: &VolumeName) -> Result<Arc<Disk>, EngineError> {
        todo!("{volume} {}", self.config.node)
    }

    pub fn disk(&self, volume: &VolumeName) -> Option<Arc<Disk>> {
        todo!("{volume}")
    }

    pub fn freeze(&self, volume: &VolumeName, live: LayerName) -> Result<(), EngineError> {
        todo!("{volume} {live}")
    }

    pub fn save_memory(
        &self,
        layer: &MemoryLayerName,
        source: &dyn PageSource,
    ) -> Result<(), EngineError> {
        todo!("{layer} {}", source.pages().len())
    }

    pub fn bring_memory(
        &self,
        layer: &MemoryLayerName,
        sink: &dyn PageSink,
    ) -> Result<(), EngineError> {
        todo!("{layer} {}", sink.finish().is_ok())
    }

    pub fn import(&self, layer: &LayerName, file: &Path) -> Result<Imported, EngineError> {
        todo!("{layer} {}", file.display())
    }

    pub fn settle(&self) {}
}
