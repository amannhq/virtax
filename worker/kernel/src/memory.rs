use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;

use virtax_machine::Bytes;

use crate::abi::{self, Plain};
use crate::failures::{NoSuchMemory, unknown};
use crate::names::MemoryName;
use crate::{MEMORY, open_device};

pub struct Memory {
    file: File,
    size: Bytes,
}

impl Memory {
    pub fn take(memory: &MemoryName) -> io::Result<Result<Self, NoSuchMemory>> {
        Self::take_at(Path::new(MEMORY), memory)
    }

    /// Takes the memory open: [`Control::write`](crate::Control::write) may
    /// go on laying into its regions until [`Memory::seal`], which a vmm
    /// calls before it first runs the machine. An ABI 1 module refuses the
    /// mode (EINVAL).
    pub fn take_open(memory: &MemoryName) -> io::Result<Result<Self, NoSuchMemory>> {
        Self::taken(Path::new(MEMORY), memory, abi::TAKE_OPEN)
    }

    pub fn take_at(device: &Path, memory: &MemoryName) -> io::Result<Result<Self, NoSuchMemory>> {
        Self::taken(device, memory, 0)
    }

    /// Seals an open take: from then on write() refuses the memory's regions.
    /// Returns once no write() into them is in flight. Sealing again, or a
    /// plain take, changes nothing and says it was sealed already.
    pub fn seal(&self) -> io::Result<Sealed> {
        // SAFETY: the ioctl takes no argument, on a descriptor this owns.
        Ok(match unsafe { abi::seal(self.file.as_raw_fd()) }? {
            0 => Sealed::Now,
            _ => Sealed::Already,
        })
    }

    fn taken(
        device: &Path,
        memory: &MemoryName,
        mode: u32,
    ) -> io::Result<Result<Self, NoSuchMemory>> {
        let file = open_device(device)?;
        let mut argument = abi::Take::zeroed();
        argument.memory = memory.encode();
        argument.mode = mode;
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::take(file.as_raw_fd(), &mut *argument) }?;
        Ok(match argument.failure {
            abi::NONE => Ok(Self {
                file,
                size: Bytes(argument.size),
            }),
            abi::NO_SUCH_MEMORY => Err(NoSuchMemory {
                memory: memory.clone(),
            }),
            other => return Err(unknown(other)),
        })
    }

    pub fn size(&self) -> Bytes {
        self.size
    }

    pub fn file(&self) -> &File {
        &self.file
    }

    pub fn release(&self, first: u64, count: u64) -> io::Result<u64> {
        let mut argument = abi::Release {
            first,
            count,
            released: 0,
        };
        // SAFETY: the argument is the struct this ioctl takes, and lives through the call.
        unsafe { abi::release(self.file.as_raw_fd(), &mut argument) }?;
        Ok(argument.released)
    }
}

/// What [`Memory::seal`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sealed {
    /// This call sealed the take.
    Now,
    /// The take was sealed already: a plain take, or one sealed before.
    Already,
}
