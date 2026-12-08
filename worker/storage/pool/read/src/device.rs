//! One namespace of the pool, opened for reads only: the only command this
//! module can send to it is Read (0x02).

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::controller::{Controller, Error, Identity, Namespace};
use crate::pdu::Sqe;
use crate::queue::{Broken, Data, Done, Queue};

/// NVMe Read: the one I/O command this tool sends.
const READ: u8 = 0x02;

#[derive(Clone, Debug)]
pub struct Options {
    pub addr: SocketAddr,
    pub subnqn: String,
    pub identity: Identity,
    pub nguid: [u8; 16],
    pub depth: u16,
    pub kato_ms: u32,
}

pub struct Device {
    pub ns: Namespace,
    pub max_bytes: usize,
    queue: Queue,
    free: Vec<u16>,
    slots: Vec<u64>,
    done: Receiver<Done>,
    inflight: usize,
    alive: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    keeper: Option<JoinHandle<()>>,
}

impl Device {
    /// Connects one controller at `o.addr` with one I/O queue and finds the
    /// namespace whose NGUID is `o.nguid`. Every namespace the controller
    /// lists is identified once (its namespace data, to compare its NGUID);
    /// only the one found is ever read, and none is written.
    pub fn open(o: &Options) -> Result<Self, Error> {
        let (tx, done) = mpsc::channel();
        let mut c = Controller::connect(o.addr, &o.subnqn, &o.identity, o.kato_ms)?;
        let ns = c
            .namespaces()?
            .into_iter()
            .find(|n| n.nguid == o.nguid)
            .ok_or_else(|| Error::Target(format!("no namespace with that NGUID at {}", o.addr)))?;
        let got = c.set_queues(1)?;
        if got.0 == 0 || got.1 == 0 {
            return Err(Error::Target("the controller gives no I/O queue".into()));
        }
        let depth = o
            .depth
            .min(((c.cap & 0xffff) as u16).saturating_add(1))
            .max(2);
        let queue = c.io_queue(1, depth, 0, tx)?;
        let page = 1usize << (12 + ((c.cap >> 48) & 0xf));
        let max_bytes = match c.info.mdts {
            0 => 1 << 20,
            m => (page << m).min(1 << 20),
        };
        let alive = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));
        let keeper = keep_alive(c, alive.clone(), stop.clone());
        Ok(Self {
            ns,
            max_bytes,
            queue,
            free: (0..depth - 1).rev().collect(),
            slots: vec![0; usize::from(depth)],
            done,
            inflight: 0,
            alive,
            stop,
            keeper: Some(keeper),
        })
    }

    pub fn bytes(&self) -> u64 {
        self.ns.blocks << self.ns.lba_shift
    }

    fn submit_read(&mut self, lba: u64, blocks: u32, tag: u64) -> Result<(), Error> {
        let cid = self
            .free
            .pop()
            .ok_or_else(|| Error::Target("no command id free".into()))?;
        self.slots[usize::from(cid)] = tag;
        self.inflight += 1;
        let sqe = Sqe::new(READ)
            .nsid(self.ns.nsid)
            .cdw(10, lba as u32)
            .cdw(11, (lba >> 32) as u32)
            .cdw(12, blocks - 1);
        let data = Data::Read(vec![0u8; (blocks as usize) << self.ns.lba_shift]);
        self.queue.submit(cid, sqe, data)?;
        Ok(())
    }

    /// Reads `len` bytes at byte `offset` of the namespace, in commands of at
    /// most [`Device::max_bytes`], several in flight.
    pub fn read_at(&mut self, offset: u64, len: usize) -> Result<Vec<u8>, Error> {
        if !self.alive.load(Ordering::Acquire) {
            return Err(Error::Target("the controller's keep alive failed".into()));
        }
        let shift = self.ns.lba_shift;
        let block = 1usize << shift;
        if !offset.is_multiple_of(block as u64) || !len.is_multiple_of(block) {
            return Err(Error::Target(format!(
                "{offset}+{len} is not block aligned"
            )));
        }
        if offset + len as u64 > self.bytes() {
            return Err(Error::Target(format!(
                "{offset}+{len} is past the namespace's end"
            )));
        }
        let step = self.max_bytes;
        let pieces: Vec<(u64, usize)> = (0..len)
            .step_by(step)
            .map(|at| (offset + at as u64, (len - at).min(step)))
            .collect();
        let mut out = vec![0u8; len];
        let mut next = 0usize;
        let mut left = pieces.len();
        while left > 0 {
            while next < pieces.len() && !self.free.is_empty() {
                let (at, n) = pieces[next];
                self.submit_read(at >> shift, (n >> shift) as u32, next as u64)?;
                next += 1;
            }
            let d = match self.done.recv_timeout(Duration::from_secs(30)) {
                Ok(d) => d,
                Err(RecvTimeoutError::Timeout) => return Err(Error::Timeout("read")),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Broken::Lost("the queue is gone".into()).into());
                }
            };
            self.free.push(d.cid);
            self.inflight -= 1;
            left -= 1;
            let tag = self.slots[usize::from(d.cid)] as usize;
            let cqe = d.result?;
            cqe.ok().map_err(|status| Error::Status {
                what: "read",
                status,
            })?;
            let Data::Read(bytes) = d.data else {
                return Err(Error::Target("a read answered no data".into()));
            };
            let (at, n) = pieces[tag];
            let start = (at - offset) as usize;
            out[start..start + n].copy_from_slice(&bytes[..n]);
        }
        Ok(out)
    }

    pub fn close(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(k) = self.keeper.take() {
            let _ = k.join();
        }
    }
}

fn keep_alive(c: Controller, alive: Arc<AtomicBool>, stop: Arc<AtomicBool>) -> JoinHandle<()> {
    let every = Duration::from_millis(u64::from(c.kato_ms.max(1000)) / 2);
    thread::spawn(move || {
        let mut c = c;
        let mut last = Instant::now();
        while !stop.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(50));
            if last.elapsed() >= every {
                last = Instant::now();
                if c.keep_alive().is_err() {
                    alive.store(false, Ordering::Release);
                }
            }
        }
        let _ = c.shutdown();
    })
}
