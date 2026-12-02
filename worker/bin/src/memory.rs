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

    /// Writes `data` into the memory named `memory` at `at`, through this
    /// worker's own mapping of it: what is written becomes the own layer of
    /// the region that lies there.
    fn write(&self, memory: &str, at: u64, data: &[u8]) -> anyhow::Result<()>;

    /// Writes `len` bytes of zeros into the memory named `memory` at `at`.
    fn zero(&self, memory: &str, at: u64, len: u64) -> anyhow::Result<()>;

    /// Lets go of this worker's own mapping of the memory named `memory`.
    fn unmap(&self, memory: &str);
}

/// The host module, and this worker's own mappings of memories it writes
/// into.
#[derive(Default)]
pub struct Module {
    mapped: std::sync::Mutex<std::collections::HashMap<String, Mapped>>,
}

/// A memory of the host module mapped into this worker, shared and writable.
struct Mapped {
    _memory: module::Memory,
    address: usize,
    size: usize,
}

impl Mapped {
    fn of(memory: module::Memory) -> anyhow::Result<Self> {
        use std::os::fd::AsRawFd;
        let size = usize::try_from(memory.size().0)?;
        // SAFETY: a shared mapping of the memory's descriptor, which the mapping keeps open as long as it lives.
        let address = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                memory.file().as_raw_fd(),
                0,
            )
        };
        if address == libc::MAP_FAILED {
            anyhow::bail!(
                "the memory is not mapped here: {}",
                std::io::Error::last_os_error()
            );
        }
        Ok(Self {
            _memory: memory,
            address: address as usize,
            size,
        })
    }

    fn range(&self, at: u64, len: usize) -> anyhow::Result<*mut u8> {
        let at = usize::try_from(at)?;
        if at.checked_add(len).is_none_or(|end| end > self.size) {
            anyhow::bail!(
                "{len} bytes at {at} lie past the end of the memory ({})",
                self.size
            );
        }
        Ok((self.address + at) as *mut u8)
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the address and size are those mmap gave.
        unsafe { libc::munmap(self.address as *mut libc::c_void, self.size) };
    }
}

impl Module {
    fn with_mapped<T>(
        &self,
        memory: &str,
        each: impl FnOnce(&Mapped) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let mut mapped = self.mapped.lock().expect("the mappings are not poisoned");
        if !mapped.contains_key(memory) {
            let name = module::MemoryName::try_from(memory)?;
            let taken = module::Memory::take(&name)?
                .map_err(|_| anyhow::anyhow!("no memory named {memory}"))?;
            mapped.insert(memory.to_owned(), Mapped::of(taken)?);
        }
        each(&mapped[memory])
    }
}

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

    fn write(&self, memory: &str, at: u64, data: &[u8]) -> anyhow::Result<()> {
        self.with_mapped(memory, |mapped| {
            let to = mapped.range(at, data.len())?;
            // SAFETY: the range lies inside the live, writable mapping, and the source is a whole slice.
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), to, data.len()) };
            Ok(())
        })
    }

    fn zero(&self, memory: &str, at: u64, len: u64) -> anyhow::Result<()> {
        let len = usize::try_from(len)?;
        self.with_mapped(memory, |mapped| {
            let to = mapped.range(at, len)?;
            // SAFETY: the range lies inside the live, writable mapping.
            unsafe { std::ptr::write_bytes(to, 0, len) };
            Ok(())
        })
    }

    fn unmap(&self, memory: &str) {
        self.mapped
            .lock()
            .expect("the mappings are not poisoned")
            .remove(memory);
    }

    fn held(&self, name: &MemoryLayerName) -> anyhow::Result<u64> {
        let runs = control()?
            .holds(&layer(name)?)?
            .map_err(|_| anyhow::anyhow!("no such layer of memory {name}"))?;
        Ok(runs.iter().map(|run| run.size.0).sum())
    }
}
