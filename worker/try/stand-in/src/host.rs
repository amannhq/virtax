use anyhow::{Context, anyhow};
use virtax_host_module as module;
use virtax_machine::Bytes;

use crate::names::{MemoryLayerName, RegionName};

pub struct Region {
    pub name: RegionName,
    pub under: Vec<MemoryLayerName>,
    pub own: MemoryLayerName,
}

pub struct Module(module::Control);

fn layer(name: &MemoryLayerName) -> anyhow::Result<module::MemoryLayerName> {
    Ok(module::MemoryLayerName::try_from(name.0.as_str())?)
}

fn region_name(name: &RegionName) -> anyhow::Result<module::RegionName> {
    Ok(module::RegionName::try_from(name.0.as_str())?)
}

impl From<module::Region> for Region {
    fn from(region: module::Region) -> Self {
        Self {
            name: region.name.as_str().into(),
            under: region
                .chain
                .under
                .iter()
                .map(|under| match under {
                    module::Under::Provided(name) | module::Under::Shared(name) => {
                        name.as_str().into()
                    }
                })
                .collect(),
            own: region.chain.own.as_str().into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Missing,
    InUse,
}

pub enum Present {
    Holds(u64),
    Absent,
}

impl Module {
    pub fn open() -> anyhow::Result<Self> {
        module::Control::open()
            .map(Self)
            .context("the host module's control device does not open")
    }

    pub fn create(&self, size: u64, over: &[MemoryLayerName]) -> anyhow::Result<Region> {
        let over = over.iter().map(layer).collect::<anyhow::Result<Vec<_>>>()?;
        Ok(self.0.create(Bytes(size), &over)??.into())
    }

    pub fn map(&self, region: &RegionName, into: &str) -> anyhow::Result<()> {
        let into = module::MemoryName::try_from(into)?;
        self.0.map(&region_name(region)?, &into, Bytes(0))??;
        Ok(())
    }

    pub fn freeze(&self, region: &RegionName) -> anyhow::Result<Region> {
        Ok(self.0.freeze(&region_name(region)?)??.into())
    }

    pub fn receive(&self, name: &MemoryLayerName, size: u64) -> anyhow::Result<()> {
        let _ = (name, size);
        Err(anyhow!("receive is not in the host module yet"))
    }

    pub fn holds(&self, name: &MemoryLayerName) -> anyhow::Result<Present> {
        let _ = name;
        Err(anyhow!("holds is not in the host module yet"))
    }

    pub fn remove(&self, region: &RegionName) -> anyhow::Result<Outcome> {
        let _ = region;
        Err(anyhow!("remove is not in the host module yet"))
    }

    pub fn forget(&self, name: &MemoryLayerName) -> anyhow::Result<Outcome> {
        let _ = name;
        Err(anyhow!("forget is not in the host module yet"))
    }
}
