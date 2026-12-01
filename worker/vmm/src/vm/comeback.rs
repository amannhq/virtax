use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use vm_memory::{Bytes, GuestAddress, GuestMemoryMmap};
use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout};

use super::arch;

pub const MAGIC: [u8; 8] = *b"virtaxcb";
pub const VERSION: u32 = 1;
pub const RANDOM: usize = 64;
pub const GENERATION: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Why {
    Booted = 0,
    Carried = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, FromBytes, IntoBytes, Immutable, KnownLayout)]
#[repr(C)]
pub struct Page {
    pub magic: [u8; 8],
    pub version: u32,
    pub why: u32,
    pub sequence: u64,
    pub time: u64,
    pub random: [u8; RANDOM],
}

fn random<const N: usize>() -> anyhow::Result<[u8; N]> {
    let mut bytes = [0; N];
    let mut filled = 0;
    while filled < N {
        let rest = &mut bytes[filled..];
        // SAFETY: the pointer and length are those of a live, writable slice.
        let got = unsafe { libc::getrandom(rest.as_mut_ptr().cast(), rest.len(), 0) };
        match usize::try_from(got) {
            Ok(got) => filled += got,
            Err(_) => {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error).context("the host gives no random bytes");
                }
            }
        }
    }
    Ok(bytes)
}

fn now() -> anyhow::Result<u64> {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("the host's clock is before 1970")?;
    Ok(u64::try_from(since.as_nanos())?)
}

pub fn read(memory: &GuestMemoryMmap) -> anyhow::Result<Option<Page>> {
    let mut bytes = [0; size_of::<Page>()];
    memory.read_slice(&mut bytes, GuestAddress(arch::COMEBACK))?;
    let page = Page::read_from_bytes(&bytes)
        .map_err(|_| anyhow::anyhow!("the page does not fit its layout"))?;
    Ok((page.magic == MAGIC && page.version == VERSION).then_some(page))
}

fn write(memory: &GuestMemoryMmap, page: &Page) -> anyhow::Result<()> {
    memory.write_slice(page.as_bytes(), GuestAddress(arch::COMEBACK))?;
    memory.write_slice(&random::<GENERATION>()?, GuestAddress(arch::GENERATION))?;
    Ok(())
}

pub fn booted(memory: &GuestMemoryMmap) -> anyhow::Result<()> {
    write(
        memory,
        &Page {
            magic: MAGIC,
            version: VERSION,
            why: Why::Booted as u32,
            sequence: 0,
            time: 0,
            random: [0; RANDOM],
        },
    )
}

pub fn carried(memory: &GuestMemoryMmap) -> anyhow::Result<()> {
    let before = read(memory)?;
    let sequence = before.map_or(0, |page| page.sequence).wrapping_add(1);
    write(
        memory,
        &Page {
            magic: MAGIC,
            version: VERSION,
            why: Why::Carried as u32,
            sequence,
            time: now()?,
            random: random()?,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> GuestMemoryMmap {
        GuestMemoryMmap::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap()
    }

    fn generation(memory: &GuestMemoryMmap) -> [u8; GENERATION] {
        let mut id = [0; GENERATION];
        memory
            .read_slice(&mut id, GuestAddress(arch::GENERATION))
            .unwrap();
        id
    }

    #[test]
    fn the_page_is_laid_out_for_the_guest_module() {
        assert_eq!(size_of::<Page>(), 96);
        assert_eq!(std::mem::offset_of!(Page, sequence), 16);
        assert_eq!(std::mem::offset_of!(Page, time), 24);
        assert_eq!(std::mem::offset_of!(Page, random), 32);
    }

    #[test]
    fn each_carry_counts_on_and_changes_the_generation() {
        let memory = memory();
        booted(&memory).unwrap();
        let first = generation(&memory);
        assert_eq!(read(&memory).unwrap().unwrap().sequence, 0);
        carried(&memory).unwrap();
        let page = read(&memory).unwrap().unwrap();
        assert_eq!(page.sequence, 1);
        assert_eq!(page.why, Why::Carried as u32);
        assert!(page.time > 1_700_000_000_000_000_000);
        assert_ne!(page.random, [0; RANDOM]);
        let second = generation(&memory);
        assert_ne!(first, second);
        carried(&memory).unwrap();
        assert_eq!(read(&memory).unwrap().unwrap().sequence, 2);
        assert_ne!(generation(&memory), second);
    }

    #[test]
    fn a_machine_from_before_the_page_starts_counting_at_one() {
        let memory = memory();
        assert_eq!(read(&memory).unwrap(), None);
        carried(&memory).unwrap();
        assert_eq!(read(&memory).unwrap().unwrap().sequence, 1);
    }
}
