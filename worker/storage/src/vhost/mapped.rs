use std::fs::File;
use std::os::fd::AsRawFd;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use vm_memory::{GuestMemoryBackend, GuestMemoryMmap, GuestMemoryRegion, MemoryRegionAddress};

#[derive(Default)]
struct Held {
    memory: Option<Arc<GuestMemoryMmap>>,
    gone: bool,
}

/// The machine's memory as the storage server maps it from its vmm: let go at
/// once when the vmm is gone, whatever is still in flight. It also counts the
/// queues that run on it: a volume whose queues run takes requests.
#[derive(Default)]
pub struct Mapped {
    held: Mutex<Held>,
    /// Held for reading while a request reads the machine's memory for what
    /// it writes to the disk, and for writing while the memory is let go: no
    /// request reads it as it is replaced, nor after.
    reading: RwLock<()>,
    rings: std::sync::atomic::AtomicUsize,
    /// The volume's writes copied and not yet given back by its disk, by
    /// this session and the ones before it.
    landing: Arc<Landing>,
}

/// A volume's writes copied from a machine's memory and not yet given back
/// by its disk, whichever session copied them: a new session of the volume
/// starts only once there are none, so that a write of a session that has
/// ended never lands after the new session's writes to the same sectors.
#[derive(Default)]
pub struct Landing {
    count: Mutex<usize>,
    landed: std::sync::Condvar,
}

impl Landing {
    fn begin(&self) {
        *locked(&self.count) += 1;
    }

    fn end(&self) {
        let mut count = locked(&self.count);
        *count -= 1;
        if *count == 0 {
            self.landed.notify_all();
        }
    }

    /// Waits until every write copied before is given back by the disk.
    pub(super) fn wait(&self, volume: &str) {
        let started = std::time::Instant::now();
        let mut count = locked(&self.count);
        let mut said = false;
        while *count > 0 {
            if !said && started.elapsed() > std::time::Duration::from_secs(1) {
                tracing::warn!(
                    volume,
                    writes = *count,
                    "a new session of the volume waits for the writes of the one before to reach its disk"
                );
                said = true;
            }
            count = self
                .landed
                .wait_timeout(count, std::time::Duration::from_millis(100))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Mapped {
    /// How many of the device's queues run now, taking requests.
    pub fn rings(&self) -> usize {
        self.rings.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn ring_started(&self) {
        self.rings.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    pub(super) fn ring_stopped(&self) {
        self.rings.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Keeps the memory the vmm gave, to let go of later; says false when the
    /// vmm is gone already, and the memory is let go of at once.
    pub(super) fn hold(&self, memory: Arc<GuestMemoryMmap>) -> bool {
        let mut held = locked(&self.held);
        if held.gone {
            drop(held);
            replace(&memory);
            return false;
        }
        held.memory = Some(memory);
        true
    }

    /// Runs `read`, which reads the machine's memory for what a request writes
    /// to the disk, while the memory is still mapped: none once it is let go,
    /// so that nothing read from memory of the storage server's own reaches
    /// the disk.
    /// A session's memory, its volume's writes counted in `landing`.
    pub fn of_volume(landing: Arc<Landing>) -> Self {
        Self {
            landing,
            ..Self::default()
        }
    }

    pub(super) fn landing(&self) -> &Landing {
        &self.landing
    }

    /// Copies a write's bytes with `copy` while the memory is mapped, and
    /// counts the write as on its way to the disk until `landed` is called:
    /// none, and not counted, once the memory is let go.
    pub(super) fn copy_for_disk<T>(&self, copy: impl FnOnce() -> T) -> Option<(T, Landed<'_>)> {
        self.while_mapped(|| {
            self.landing.begin();
            (copy(), Landed(&self.landing))
        })
    }

    pub(super) fn while_mapped<T>(&self, read: impl FnOnce() -> T) -> Option<T> {
        let _reading = self.reading.read().unwrap_or_else(PoisonError::into_inner);
        if locked(&self.held).gone {
            return None;
        }
        Some(read())
    }

    /// Lets go of the machine's memory: what the storage server mapped of it
    /// becomes memory of its own, and the file it was mapped from is closed.
    /// It waits for a request that reads the memory for the disk to be done
    /// with it; any other request still in flight reads and writes that
    /// memory of its own, and none writes it to the disk.
    pub fn let_go(&self) {
        let _letting_go = self.reading.write().unwrap_or_else(PoisonError::into_inner);
        let memory = {
            let mut held = locked(&self.held);
            held.gone = true;
            held.memory.clone()
        };
        if let Some(memory) = memory {
            replace(&memory);
        }
    }
}

fn replace(memory: &GuestMemoryMmap) {
    let null = File::open("/dev/null");
    let mut regions = 0;
    for region in memory.iter() {
        let Ok(start) = region.get_host_address(MemoryRegionAddress(0)) else {
            continue;
        };
        let Ok(len) = usize::try_from(region.len()) else {
            continue;
        };
        // SAFETY: the range is one region of a mapping that `memory` keeps mapped until it is
        // dropped, so nothing else lives there; MAP_FIXED puts private anonymous memory over it at
        // the same address, and the region's own munmap later removes that.
        let mapped = unsafe {
            libc::mmap(
                start.cast(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED | libc::MAP_NORESERVE,
                -1,
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            tracing::error!(error = %std::io::Error::last_os_error(), "cannot let go of the machine's memory");
            continue;
        }
        if let (Some(file), Ok(null)) = (region.file_offset(), null.as_ref()) {
            // SAFETY: both descriptors are open; dup2 makes the region's descriptor refer to
            // /dev/null, and the region still owns and closes it.
            unsafe { libc::dup2(null.as_raw_fd(), file.file().as_raw_fd()) };
        }
        regions += 1;
    }
    tracing::info!(regions, "the machine's memory is let go");
}

/// A write counted on its way to the disk, until it is dropped.
pub(super) struct Landed<'a>(&'a Landing);

impl Drop for Landed<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}
