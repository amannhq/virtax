use std::fs::File;
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::thread::JoinHandle;

use virtio_queue::{Queue, QueueT};
use vm_memory::{Bytes, GuestMemoryMmap};
use vmm_sys_util::eventfd::{EFD_NONBLOCK, EventFd};

use super::{
    Activation, Active, Backend, Position, Positions, RING_EVENT_IDX, RING_INDIRECT_DESC, VERSION_1,
};

const QUEUE_SIZE: u16 = 256;
const FLUSH: u32 = 0;
const DONE: u32 = 0;
const FAILED: u32 = 1;

struct Worker {
    stop: EventFd,
    thread: JoinHandle<Queue>,
}

pub struct Pmem {
    file: Arc<File>,
    start: u64,
    size: u64,
    worker: Option<Worker>,
}

impl Pmem {
    pub fn new(file: File, start: u64, size: u64) -> Self {
        Self {
            file: Arc::new(file),
            start,
            size,
            worker: None,
        }
    }
}

impl Backend for Pmem {
    fn id(&self) -> u16 {
        27
    }

    fn class(&self) -> u32 {
        0x05_80_00
    }

    fn features(&self) -> u64 {
        VERSION_1 | RING_EVENT_IDX | RING_INDIRECT_DESC
    }

    fn queues(&self) -> u16 {
        1
    }

    fn queue_size(&self) -> u16 {
        QUEUE_SIZE
    }

    fn read_config(&self, offset: u64, data: &mut [u8]) {
        let mut config = [0u8; 16];
        config[0..8].copy_from_slice(&self.start.to_le_bytes());
        config[8..16].copy_from_slice(&self.size.to_le_bytes());
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = usize::try_from(offset)
                .ok()
                .and_then(|offset| config.get(offset + index))
                .copied()
                .unwrap_or(0);
        }
    }

    fn activate(&mut self, activation: Activation) -> anyhow::Result<()> {
        self.reset();
        let Some(active) = activation.queues.into_iter().next().flatten() else {
            return Ok(());
        };
        let stop = EventFd::new(EFD_NONBLOCK)?;
        let serving = Serving {
            memory: activation.memory,
            file: self.file.clone(),
            stop: stop.try_clone()?,
            active,
        };
        let thread = std::thread::Builder::new()
            .name("virtax-pmem".into())
            .spawn(move || serving.run())?;
        self.worker = Some(Worker { stop, thread });
        Ok(())
    }

    fn quiesce(&mut self) -> anyhow::Result<Positions> {
        let Some(worker) = self.worker.take() else {
            return Ok(vec![None]);
        };
        worker.stop.write(1)?;
        let queue = worker
            .thread
            .join()
            .map_err(|_| anyhow::anyhow!("the assets' queue thread panicked"))?;
        Ok(vec![Some(Position::of(&queue))])
    }

    fn reset(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.stop.write(1);
            let _ = worker.thread.join();
        }
    }
}

impl Drop for Pmem {
    fn drop(&mut self) {
        self.reset();
    }
}

struct Serving {
    memory: GuestMemoryMmap,
    file: Arc<File>,
    stop: EventFd,
    active: Active,
}

impl Serving {
    fn run(mut self) -> Queue {
        if let Err(error) = self.serve() {
            tracing::warn!(%error, "the assets' queue failed");
        }
        loop {
            let mut polled = [
                libc::pollfd {
                    fd: self.active.kick.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: self.stop.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: polled is a valid array of two pollfd that outlives the call.
            let ready = unsafe { libc::poll(polled.as_mut_ptr(), 2, -1) };
            if ready < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if polled[1].revents != 0 {
                break;
            }
            if polled[0].revents != 0 {
                let _ = self.active.kick.read();
                if let Err(error) = self.serve() {
                    tracing::warn!(%error, "the assets' queue failed");
                    break;
                }
            }
        }
        self.active.queue
    }

    fn serve(&mut self) -> Result<(), virtio_queue::Error> {
        let memory = &self.memory;
        let queue: &mut Queue = &mut self.active.queue;
        loop {
            queue.disable_notification(memory)?;
            while let Some(chain) = queue.pop_descriptor_chain(memory) {
                let head = chain.head_index();
                let descriptors: Vec<_> = chain.collect();
                let written = answer(memory, &self.file, &descriptors);
                queue.add_used(memory, head, written)?;
            }
            if !queue.enable_notification(memory)? {
                break;
            }
        }
        if queue.needs_notification(memory)? {
            self.active.interrupt.trigger();
        }
        Ok(())
    }
}

fn answer(
    memory: &GuestMemoryMmap,
    file: &File,
    descriptors: &[virtio_queue::desc::split::Descriptor],
) -> u32 {
    let (Some(request), Some(response)) = (descriptors.first(), descriptors.last()) else {
        return 0;
    };
    if descriptors.len() < 2 || !response.is_write_only() {
        return 0;
    }
    let code = match memory.read_obj::<u32>(request.addr()).map(u32::from_le) {
        Ok(FLUSH) => match file.sync_data() {
            Ok(()) => DONE,
            Err(error) => {
                tracing::warn!(%error, "the assets cannot be flushed");
                FAILED
            }
        },
        Ok(_) | Err(_) => FAILED,
    };
    match memory.write_obj(code.to_le(), response.addr()) {
        Ok(()) => 4,
        Err(_) => 0,
    }
}
