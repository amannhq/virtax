use anyhow::Context;
use virtax_host_module as module;
use virtax_machine::Bytes;

use crate::names::{MemoryLayerName, RegionName};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub name: RegionName,
    pub under: Vec<MemoryLayerName>,
    pub own: MemoryLayerName,
}

/// How a layer to be received is found: made now, or held already from an
/// earlier try, in which case it is filled again whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Received {
    Made,
    HeldAlready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Missing,
    InUse,
}

pub trait Memory: Send + Sync + 'static {
    fn create(
        &self,
        size: u64,
        over: &[MemoryLayerName],
        own: &MemoryLayerName,
    ) -> anyhow::Result<Made>;

    fn map(&self, region: &RegionName, into: &str, at: u64) -> anyhow::Result<()>;

    fn freeze(&self, region: &RegionName, own: &MemoryLayerName) -> anyhow::Result<Made>;

    /// The shared layers `layers`, bottom to top, which lie one on the other
    /// under `region`, made into one named `as_` that takes their place.
    fn merge(
        &self,
        region: &RegionName,
        layers: &[MemoryLayerName],
        as_: &MemoryLayerName,
    ) -> anyhow::Result<Made>;

    fn receive(&self, layer: &MemoryLayerName, size: u64) -> anyhow::Result<Received>;

    fn remove(&self, region: &RegionName) -> anyhow::Result<Outcome>;

    fn forget(&self, layer: &MemoryLayerName) -> anyhow::Result<Outcome>;

    fn held(&self, layer: &MemoryLayerName) -> anyhow::Result<u64>;

    /// The pages of `region`, `size` bytes, written since this was last asked:
    /// runs of (start in the region, bytes).
    fn written(&self, region: &RegionName, size: u64) -> anyhow::Result<Vec<(u64, u64)>> {
        let _ = (region, size);
        Ok(Vec::new())
    }

    /// The pages `layer` has of its own: runs of (start in the region, bytes).
    fn holds(&self, layer: &MemoryLayerName) -> anyhow::Result<Vec<(u64, u64)>> {
        let _ = layer;
        Ok(Vec::new())
    }

    /// The whole memory of a machine, to read pages out of while it runs.
    fn reader(&self, memory: &str) -> anyhow::Result<std::sync::Arc<dyn PagesOut>> {
        let _ = memory;
        Ok(std::sync::Arc::new(Zeros))
    }
}

/// A machine's memory, read while the machine runs: a page read may be
/// written meanwhile, which the next round's written pages then carry.
pub trait PagesOut: Send + Sync {
    fn read(&self, at: u64, into: &mut [u8]) -> anyhow::Result<()>;
}

/// Memory that is all zeros, for the module's stand-ins.
pub struct Zeros;

impl PagesOut for Zeros {
    fn read(&self, _at: u64, into: &mut [u8]) -> anyhow::Result<()> {
        into.fill(0);
        Ok(())
    }
}

/// A machine's memory taken from the module and mapped to be read only: a
/// read fault is served without anything being written.
pub struct Mapped {
    _taken: module::Memory,
    base: std::ptr::NonNull<u8>,
    size: usize,
}

// SAFETY: the mapping is read only and lives as long as the struct; reading
// it from several threads at once is what it is for.
unsafe impl Send for Mapped {}
// SAFETY: as above.
unsafe impl Sync for Mapped {}

impl Mapped {
    fn take(memory: &str) -> anyhow::Result<Self> {
        use std::os::fd::AsRawFd;
        let name = module::MemoryName::try_from(memory)?;
        let taken = module::Memory::take(&name)?
            .map_err(|_| anyhow::anyhow!("the host module has no memory named {memory}"))?;
        let size = usize::try_from(taken.size().0)?;
        // SAFETY: a fresh read-only shared mapping of the memory file the module handed out, of its size.
        let base = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ,
                libc::MAP_SHARED,
                taken.file().as_raw_fd(),
                0,
            )
        };
        if base == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("the memory {memory} is not mapped to be read"));
        }
        let base = std::ptr::NonNull::new(base.cast::<u8>())
            .ok_or_else(|| anyhow::anyhow!("the memory {memory} is mapped at nothing"))?;
        Ok(Self {
            _taken: taken,
            base,
            size,
        })
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the mapping made in take, of this size, unmapped once.
        unsafe { libc::munmap(self.base.as_ptr().cast(), self.size) };
    }
}

impl PagesOut for Mapped {
    fn read(&self, at: u64, into: &mut [u8]) -> anyhow::Result<()> {
        let at = usize::try_from(at)?;
        anyhow::ensure!(
            at.checked_add(into.len())
                .is_some_and(|end| end <= self.size),
            "pages at {at} for {} bytes lie past the memory's {} bytes",
            into.len(),
            self.size
        );
        // SAFETY: the range is inside the read-only mapping, which lives as long as self.
        let from = unsafe { std::slice::from_raw_parts(self.base.as_ptr().add(at), into.len()) };
        into.copy_from_slice(from);
        Ok(())
    }
}

pub struct Module;

fn control() -> anyhow::Result<module::Control> {
    module::Control::open().context("the host module's control device does not open")
}

fn layer(name: &MemoryLayerName) -> anyhow::Result<module::MemoryLayerName> {
    Ok(module::MemoryLayerName::try_from(name.0.as_str())?)
}

fn region_name(name: &RegionName) -> anyhow::Result<module::RegionName> {
    Ok(module::RegionName::try_from(name.0.as_str())?)
}

impl From<module::Region> for Made {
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

impl Memory for Module {
    fn create(
        &self,
        size: u64,
        over: &[MemoryLayerName],
        own: &MemoryLayerName,
    ) -> anyhow::Result<Made> {
        let over = over.iter().map(layer).collect::<anyhow::Result<Vec<_>>>()?;
        Ok(control()?.create(Bytes(size), &over, &layer(own)?)??.into())
    }

    fn map(&self, region: &RegionName, into: &str, at: u64) -> anyhow::Result<()> {
        let into = module::MemoryName::try_from(into)?;
        control()?.map(&region_name(region)?, &into, Bytes(at))??;
        Ok(())
    }

    fn freeze(&self, region: &RegionName, own: &MemoryLayerName) -> anyhow::Result<Made> {
        Ok(control()?
            .freeze(&region_name(region)?, &layer(own)?)??
            .into())
    }

    fn merge(
        &self,
        region: &RegionName,
        layers: &[MemoryLayerName],
        as_: &MemoryLayerName,
    ) -> anyhow::Result<Made> {
        let layers = layers
            .iter()
            .map(layer)
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(control()?
            .merge(&region_name(region)?, &layers, &layer(as_)?)??
            .into())
    }

    fn receive(&self, name: &MemoryLayerName, size: u64) -> anyhow::Result<Received> {
        Ok(match control()?.receive(&layer(name)?, Bytes(size))? {
            Ok(_) => Received::Made,
            Err(module::LayerExists { .. }) => Received::HeldAlready,
        })
    }

    fn remove(&self, region: &RegionName) -> anyhow::Result<Outcome> {
        Ok(match control()?.remove(&region_name(region)?)? {
            Ok(_) => Outcome::Done,
            Err(module::RemoveFailure::NoSuchRegion(_)) => Outcome::Missing,
            Err(module::RemoveFailure::RegionInUse(_)) => Outcome::InUse,
        })
    }

    fn forget(&self, name: &MemoryLayerName) -> anyhow::Result<Outcome> {
        Ok(match control()?.forget(&layer(name)?)? {
            Ok(_) => Outcome::Done,
            Err(module::ForgetFailure::NoSuchLayer(_)) => Outcome::Missing,
            Err(module::ForgetFailure::LayerInUse(_)) => Outcome::InUse,
        })
    }

    fn held(&self, name: &MemoryLayerName) -> anyhow::Result<u64> {
        let runs = control()?
            .holds(&layer(name)?)?
            .map_err(|_| anyhow::anyhow!("no such layer of memory {name}"))?;
        Ok(runs.iter().map(|run| run.size.0).sum())
    }

    fn written(&self, region: &RegionName, size: u64) -> anyhow::Result<Vec<(u64, u64)>> {
        let runs = control()?
            .written(&region_name(region)?, Bytes(size))?
            .map_err(|_| anyhow::anyhow!("no such region {region}"))?;
        Ok(runs.iter().map(|run| (run.from.0, run.size.0)).collect())
    }

    fn holds(&self, name: &MemoryLayerName) -> anyhow::Result<Vec<(u64, u64)>> {
        let runs = control()?
            .holds(&layer(name)?)?
            .map_err(|_| anyhow::anyhow!("no such layer of memory {name}"))?;
        Ok(runs.iter().map(|run| (run.from.0, run.size.0)).collect())
    }

    fn reader(&self, memory: &str) -> anyhow::Result<std::sync::Arc<dyn PagesOut>> {
        Ok(std::sync::Arc::new(Mapped::take(memory)?))
    }
}
