use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::Arc;

use anyhow::Context;
use kvm_bindings::kvm_userspace_memory_region;
use kvm_ioctls::VmFd;
use vhost::VhostUserMemoryRegionInfo;
use virtax_host_module::{Memory, MemoryName};
use vm_memory::mmap::MmapRegion;
use vm_memory::{
    FileOffset, GuestAddress, GuestMemoryBackend, GuestMemoryMmap, GuestMemoryRegion,
    GuestRegionMmap,
};

use super::arch::{self, Stretch};

#[derive(Debug, Clone)]
pub enum Backing {
    Plain,
    Module(MemoryName),
    File(Arc<File>),
}

impl Backing {
    pub fn keeps_contents(&self) -> bool {
        match self {
            Self::Plain => false,
            Self::Module(_) | Self::File(_) => true,
        }
    }
}

pub fn plain(size: u64) -> anyhow::Result<File> {
    // SAFETY: the name is a valid C string and memfd_create takes no other pointer.
    let fd = unsafe { libc::memfd_create(c"virtax-memory".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()).context("cannot make the machine's memory");
    }
    // SAFETY: memfd_create returned a new descriptor that nothing else owns.
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(size)
        .context("cannot size the machine's memory")?;
    Ok(file)
}

fn module(name: &MemoryName, size: u64) -> anyhow::Result<File> {
    let memory = Memory::take(name)
        .with_context(|| format!("cannot reach the host module for the memory {name}"))?
        .map_err(|missing| anyhow::anyhow!("the host module has no memory {}", missing.memory))?;
    anyhow::ensure!(
        memory.size().0 >= size,
        "the memory {name} holds {} bytes, less than the machine's {size}",
        memory.size().0
    );
    Ok(memory.file().try_clone()?)
}

pub fn make(backing: &Backing, size: u64) -> anyhow::Result<GuestMemoryMmap> {
    let file = match backing {
        Backing::Plain => Arc::new(plain(size)?),
        Backing::Module(name) => Arc::new(module(name, size)?),
        Backing::File(file) => {
            let length = file.metadata()?.len();
            anyhow::ensure!(
                length >= size,
                "the memory's file holds {length} bytes, less than the machine's {size}"
            );
            file.clone()
        }
    };
    let regions = arch::ram(size)
        .iter()
        .map(|Stretch { at, size, offset }| {
            let mapping = MmapRegion::from_file(
                FileOffset::from_arc(file.clone(), *offset),
                usize::try_from(*size)?,
            )?;
            GuestRegionMmap::new(mapping, GuestAddress(*at))
                .context("a stretch of memory does not fit its place")
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(GuestMemoryMmap::from_regions(regions)?)
}

pub fn register(vm: &VmFd, memory: &GuestMemoryMmap) -> anyhow::Result<()> {
    for (slot, region) in memory.iter().enumerate() {
        let entry = kvm_userspace_memory_region {
            slot: u32::try_from(slot)?,
            flags: 0,
            guest_phys_addr: region.start_addr().0,
            memory_size: region.len(),
            userspace_addr: region.as_ptr().addr() as u64,
        };
        // SAFETY: the region is a live mapping of memory held by the machine for as long as the VM exists.
        unsafe { vm.set_user_memory_region(entry) }?;
    }
    Ok(())
}

pub struct Shown {
    _mapping: MmapRegion,
}

pub fn show_readonly(vm: &VmFd, slot: u32, file: &File, at: u64) -> anyhow::Result<Shown> {
    let size = file.metadata()?.len();
    let mapping = MmapRegion::build(
        Some(FileOffset::new(file.try_clone()?, 0)),
        usize::try_from(size)?,
        libc::PROT_READ,
        libc::MAP_SHARED | libc::MAP_NORESERVE,
    )
    .context("cannot map the assets")?;
    let entry = kvm_userspace_memory_region {
        slot,
        flags: kvm_bindings::KVM_MEM_READONLY,
        guest_phys_addr: at,
        memory_size: size,
        userspace_addr: mapping.as_ptr().addr() as u64,
    };
    // SAFETY: the mapping is kept in Shown, which the machine holds for as long as the VM exists.
    unsafe { vm.set_user_memory_region(entry) }?;
    Ok(Shown { _mapping: mapping })
}

pub fn shared(memory: &GuestMemoryMmap) -> Vec<VhostUserMemoryRegionInfo> {
    memory
        .iter()
        .filter_map(|region| {
            let file = region.file_offset()?;
            Some(VhostUserMemoryRegionInfo {
                guest_phys_addr: region.start_addr().0,
                memory_size: region.len(),
                userspace_addr: region.as_ptr().addr() as u64,
                mmap_offset: file.start(),
                mmap_handle: file.file().as_raw_fd(),
            })
        })
        .collect()
}
