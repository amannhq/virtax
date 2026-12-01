use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;

use virtio_queue::{Queue, QueueT};
use vm_memory::{GuestAddress, GuestMemoryBackend, GuestMemoryMmap, GuestMemoryRegion};
use vmm_sys_util::eventfd::{EFD_NONBLOCK, EventFd};

use super::{Activation, Active, Backend, Position, Positions, RING_EVENT_IDX, VERSION_1};

const QUEUE_SIZE: u16 = 128;
const REPORTING: u64 = 1 << 5;
const INFLATE: usize = 0;
const DEFLATE: usize = 1;
const REPORT: usize = 2;
const QUEUES: u16 = 3;
const CONFIG: usize = 8;

#[derive(Default)]
pub struct Given(AtomicU64);

impl Given {
    pub fn bytes(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

struct Worker {
    stop: EventFd,
    thread: JoinHandle<Vec<Option<Queue>>>,
}

pub struct Balloon {
    given: Arc<Given>,
    worker: Option<Worker>,
}

impl Balloon {
    pub fn new(given: Arc<Given>) -> Self {
        Self {
            given,
            worker: None,
        }
    }
}

impl Backend for Balloon {
    fn id(&self) -> u16 {
        5
    }

    fn class(&self) -> u32 {
        0x05_00_00
    }

    fn features(&self) -> u64 {
        VERSION_1 | RING_EVENT_IDX | REPORTING
    }

    fn queues(&self) -> u16 {
        QUEUES
    }

    fn queue_size(&self) -> u16 {
        QUEUE_SIZE
    }

    fn read_config(&self, _offset: u64, data: &mut [u8]) {
        let config = [0u8; CONFIG];
        for (byte, value) in data
            .iter_mut()
            .zip(config.iter().chain(std::iter::repeat(&0)))
        {
            *byte = *value;
        }
    }

    fn activate(&mut self, activation: Activation) -> anyhow::Result<()> {
        self.reset();
        let stop = EventFd::new(EFD_NONBLOCK)?;
        let serving = Serving {
            memory: activation.memory,
            given: self.given.clone(),
            stop: stop.try_clone()?,
            queues: activation.queues,
        };
        let thread = std::thread::Builder::new()
            .name("virtax-balloon".into())
            .spawn(move || serving.run())?;
        self.worker = Some(Worker { stop, thread });
        Ok(())
    }

    fn quiesce(&mut self) -> anyhow::Result<Positions> {
        let Some(worker) = self.worker.take() else {
            return Ok(vec![None; usize::from(QUEUES)]);
        };
        worker.stop.write(1)?;
        let queues = worker
            .thread
            .join()
            .map_err(|_| anyhow::anyhow!("the balloon's queue thread panicked"))?;
        Ok(queues
            .iter()
            .map(|queue| queue.as_ref().map(Position::of))
            .collect())
    }

    fn reset(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.stop.write(1);
            let _ = worker.thread.join();
        }
    }
}

impl Drop for Balloon {
    fn drop(&mut self) {
        self.reset();
    }
}

struct Serving {
    memory: GuestMemoryMmap,
    given: Arc<Given>,
    stop: EventFd,
    queues: Vec<Option<Active>>,
}

impl Serving {
    fn run(mut self) -> Vec<Option<Queue>> {
        for index in [INFLATE, DEFLATE, REPORT] {
            self.serve(index);
        }
        loop {
            let mut polled: Vec<libc::pollfd> = self
                .queues
                .iter()
                .map(|active| libc::pollfd {
                    fd: active.as_ref().map_or(-1, |active| active.kick.as_raw_fd()),
                    events: libc::POLLIN,
                    revents: 0,
                })
                .collect();
            polled.push(libc::pollfd {
                fd: self.stop.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
            let count = libc::nfds_t::try_from(polled.len()).unwrap_or(0);
            // SAFETY: polled is a valid array of pollfd of that length that outlives the call.
            let ready = unsafe { libc::poll(polled.as_mut_ptr(), count, -1) };
            if ready < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if polled.last().is_some_and(|stop| stop.revents != 0) {
                break;
            }
            for index in 0..self.queues.len() {
                if polled[index].revents != 0 {
                    if let Some(active) = &self.queues[index] {
                        let _ = active.kick.read();
                    }
                    self.serve(index);
                }
            }
        }
        self.queues
            .into_iter()
            .map(|active| active.map(|active| active.queue))
            .collect()
    }

    fn serve(&mut self, index: usize) {
        let memory = &self.memory;
        let given = &self.given;
        let Some(Some(active)) = self.queues.get_mut(index) else {
            return;
        };
        let served = (|| -> Result<(), virtio_queue::Error> {
            let queue: &mut Queue = &mut active.queue;
            loop {
                queue.disable_notification(memory)?;
                while let Some(chain) = queue.pop_descriptor_chain(memory) {
                    let head = chain.head_index();
                    if index == REPORT {
                        for descriptor in chain {
                            let bytes =
                                give_back(memory, descriptor.addr(), u64::from(descriptor.len()));
                            given.0.fetch_add(bytes, Ordering::Relaxed);
                        }
                    }
                    queue.add_used(memory, head, 0)?;
                }
                if !queue.enable_notification(memory)? {
                    break;
                }
            }
            if queue.needs_notification(memory)? {
                active.interrupt.trigger();
            }
            Ok(())
        })();
        if let Err(error) = served {
            tracing::warn!(%error, queue = index, "the balloon's queue failed");
        }
    }
}

fn give_back(memory: &GuestMemoryMmap, at: GuestAddress, length: u64) -> u64 {
    let Some(region) = memory.find_region(at) else {
        return 0;
    };
    let Some(file) = region.file_offset() else {
        return 0;
    };
    let within = at.0 - region.start_addr().0;
    let length = length.min(region.len() - within);
    let start = file.start() + within;
    let (Ok(start), Ok(size)) = (i64::try_from(start), i64::try_from(length)) else {
        return 0;
    };
    // SAFETY: fallocate takes an open descriptor and plain numbers.
    let done = unsafe {
        libc::fallocate(
            file.file().as_raw_fd(),
            libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
            start,
            size,
        )
    };
    if done != 0 {
        tracing::warn!(error = %std::io::Error::last_os_error(), "cannot give reported memory back to the host");
        return 0;
    }
    length
}
