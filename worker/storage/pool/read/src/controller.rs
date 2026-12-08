use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::pdu::{self, Cqe, Sqe};
use crate::queue::{Broken, Data, Done, Queue};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Broken(#[from] Broken),
    #[error("{what}: {status}")]
    Status {
        what: &'static str,
        status: pdu::Status,
    },
    #[error("{0} timed out")]
    Timeout(&'static str),
    #[error("{0}")]
    Target(String),
}

#[derive(Clone, Debug)]
pub struct Identity {
    pub hostnqn: String,
    pub hostid: [u8; 16],
}

#[derive(Clone, Debug)]
pub struct ControllerInfo {
    pub mdts: u8,
    pub ioccsz: u32,
}

#[derive(Clone, Debug)]
pub struct Namespace {
    pub nsid: u32,
    pub nguid: [u8; 16],
    pub blocks: u64,
    pub lba_shift: u8,
    pub ana_group: u32,
}

pub struct Controller {
    pub addr: SocketAddr,
    pub cntlid: u16,
    pub cap: u64,
    pub info: ControllerInfo,
    pub kato_ms: u32,
    subnqn: String,
    identity: Identity,
    admin: Queue,
    done: Receiver<Done>,
    next: u16,
}

pub const CC: u32 = 0x14;
pub const CSTS: u32 = 0x1c;
pub const CAP: u32 = 0x00;

fn fabrics(fctype: u8) -> Sqe {
    Sqe::new(0x7f).byte(4, fctype)
}

fn connect_data(identity: &Identity, cntlid: u16, subnqn: &str) -> Arc<Vec<u8>> {
    let mut d = vec![0u8; 1024];
    d[0..16].copy_from_slice(&identity.hostid);
    d[16..18].copy_from_slice(&cntlid.to_le_bytes());
    let s = subnqn.as_bytes();
    d[256..256 + s.len().min(255)].copy_from_slice(&s[..s.len().min(255)]);
    let h = identity.hostnqn.as_bytes();
    d[512..512 + h.len().min(255)].copy_from_slice(&h[..h.len().min(255)]);
    Arc::new(d)
}

impl Controller {
    pub fn connect(
        addr: SocketAddr,
        subnqn: &str,
        identity: &Identity,
        kato_ms: u32,
    ) -> Result<Self, Error> {
        let (tx, done) = mpsc::channel();
        let admin = Queue::open(addr, usize::MAX, tx)?;
        let mut c = Self {
            addr,
            cntlid: 0xffff,
            cap: 0,
            info: empty_info(),
            kato_ms,
            subnqn: subnqn.to_string(),
            identity: identity.clone(),
            admin,
            done,
            next: 0,
        };
        let sqe = fabrics(0x01)
            .u16_at(40, 0)
            .u16_at(42, 0)
            .u16_at(44, 31)
            .u32_at(48, kato_ms);
        let data = connect_data(identity, 0xffff, subnqn);
        let (cqe, _) = c.admin_cmd("connect", sqe, Data::Write(data, 0, 1024))?;
        let result = cqe.ok().map_err(|status| Error::Status {
            what: "connect",
            status,
        })?;
        c.cntlid = (result & 0xffff) as u16;
        if (result >> 16) & 0x3 != 0 {
            return Err(Error::Target(format!(
                "target asks for authentication (result {result:#x})"
            )));
        }
        c.cap = c.prop_get(CAP, true)?;
        let cc: u32 = (6 << 16) | (4 << 20) | 1;
        c.prop_set(CC, u64::from(cc))?;
        let timeout = Duration::from_millis(500 * ((c.cap >> 24) & 0xff).max(1));
        let start = Instant::now();
        loop {
            let csts = c.prop_get(CSTS, false)?;
            if csts & 2 != 0 {
                return Err(Error::Target("controller fatal status".into()));
            }
            if csts & 1 != 0 {
                break;
            }
            if start.elapsed() > timeout {
                return Err(Error::Timeout("controller enable"));
            }
            thread::sleep(Duration::from_millis(5));
        }
        let id = c.identify(0, 1, 0)?;
        c.info = parse_controller(&id);
        Ok(c)
    }

    fn admin_cmd(
        &mut self,
        what: &'static str,
        sqe: Sqe,
        data: Data,
    ) -> Result<(Cqe, Data), Error> {
        self.next = (self.next + 1) % 30;
        let cid = self.next;
        self.admin.submit(cid, sqe, data)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.done.recv_timeout(left) {
                Ok(d) if d.cid == cid => return Ok((d.result?, d.data)),
                Ok(_) => continue,
                Err(RecvTimeoutError::Timeout) => return Err(Error::Timeout(what)),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Broken::Lost("admin queue gone".into()).into());
                }
            }
        }
    }

    fn checked(&mut self, what: &'static str, sqe: Sqe, data: Data) -> Result<(u64, Data), Error> {
        let (cqe, data) = self.admin_cmd(what, sqe, data)?;
        let r = cqe.ok().map_err(|status| Error::Status { what, status })?;
        Ok((r, data))
    }

    pub fn prop_get(&mut self, offset: u32, wide: bool) -> Result<u64, Error> {
        let sqe = fabrics(0x04).byte(40, u8::from(wide)).u32_at(44, offset);
        Ok(self.checked("property get", sqe, Data::None)?.0)
    }

    pub fn prop_set(&mut self, offset: u32, value: u64) -> Result<(), Error> {
        let sqe = fabrics(0x00).u32_at(44, offset).u64_at(48, value);
        self.checked("property set", sqe, Data::None)?;
        Ok(())
    }

    pub fn identify(&mut self, nsid: u32, cns: u8, csi: u8) -> Result<Vec<u8>, Error> {
        let sqe = Sqe::new(0x06)
            .nsid(nsid)
            .cdw(10, u32::from(cns))
            .cdw(11, u32::from(csi) << 24);
        match self.checked("identify", sqe, Data::Read(vec![0u8; 4096]))? {
            (_, Data::Read(b)) => Ok(b),
            _ => Err(Error::Target("identify returned no data".into())),
        }
    }

    /// The asymmetric namespace access log, with the namespaces of each group
    /// (Get Log Page, which only reads).
    pub fn ana_log(&mut self) -> Result<Vec<u8>, Error> {
        let len = 4096usize;
        let dwords = (len / 4 - 1) as u32;
        let sqe = Sqe::new(0x02)
            .nsid(0xffff_ffff)
            .cdw(10, 0x0c | ((dwords & 0xffff) << 16))
            .cdw(11, dwords >> 16);
        match self.checked(
            "get log page: asymmetric namespace access",
            sqe,
            Data::Read(vec![0u8; len]),
        )? {
            (_, Data::Read(b)) => Ok(b),
            _ => Err(Error::Target("get log page returned no data".into())),
        }
    }

    pub fn namespaces(&mut self) -> Result<Vec<Namespace>, Error> {
        let list = self.identify(0, 2, 0)?;
        let ids: Vec<u32> = list
            .chunks(4)
            .map(|c| pdu::le32(c, 0))
            .take_while(|&n| n != 0)
            .collect();
        ids.into_iter().map(|n| self.namespace(n)).collect()
    }

    pub fn namespace(&mut self, nsid: u32) -> Result<Namespace, Error> {
        let b = self.identify(nsid, 0, 0)?;
        let flbas = usize::from(b[26] & 0xf);
        let lbaf = &b[128 + flbas * 4..128 + flbas * 4 + 4];
        let mut nguid = [0u8; 16];
        nguid.copy_from_slice(&b[104..120]);
        Ok(Namespace {
            nsid,
            nguid,
            blocks: pdu::le64(&b, 0),
            lba_shift: lbaf[2],
            ana_group: pdu::le32(&b, 92),
        })
    }

    pub fn set_queues(&mut self, n: u16) -> Result<(u16, u16), Error> {
        let want = u32::from(n - 1);
        let sqe = Sqe::new(0x09).cdw(10, 0x07).cdw(11, (want << 16) | want);
        let (r, _) = self.checked("set features: number of queues", sqe, Data::None)?;
        Ok(((r & 0xffff) as u16 + 1, ((r >> 16) & 0xffff) as u16 + 1))
    }

    pub fn queue_spec(&self) -> QueueSpec {
        QueueSpec {
            addr: self.addr,
            subnqn: self.subnqn.clone(),
            identity: self.identity.clone(),
            cntlid: self.cntlid,
            in_capsule: (self.info.ioccsz as usize * 16).saturating_sub(64),
        }
    }

    pub fn io_queue(
        &self,
        qid: u16,
        depth: u16,
        index: usize,
        tx: mpsc::Sender<Done>,
    ) -> Result<Queue, Error> {
        self.queue_spec().connect(qid, depth, index, tx)
    }

    pub fn keep_alive(&mut self) -> Result<(), Error> {
        self.checked("keep alive", Sqe::new(0x18), Data::None)?;
        Ok(())
    }

    pub fn shutdown(&mut self) -> Result<(), Error> {
        let cc = self.prop_get(CC, false)?;
        self.prop_set(CC, (cc & !(3 << 14)) | (1 << 14))?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if (self.prop_get(CSTS, false)? >> 2) & 3 == 2 {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(10));
        }
        Err(Error::Timeout("shutdown"))
    }
}

#[derive(Clone, Debug)]
pub struct QueueSpec {
    pub addr: SocketAddr,
    pub subnqn: String,
    pub identity: Identity,
    pub cntlid: u16,
    pub in_capsule: usize,
}

impl QueueSpec {
    pub fn connect(
        &self,
        qid: u16,
        depth: u16,
        index: usize,
        tx: mpsc::Sender<Done>,
    ) -> Result<Queue, Error> {
        let (qtx, qrx) = mpsc::channel();
        let mut q = Queue::open(self.addr, index, qtx)?;
        let sqe = fabrics(0x01).u16_at(42, qid).u16_at(44, depth - 1);
        let data = connect_data(&self.identity, self.cntlid, &self.subnqn);
        q.submit(0, sqe, Data::Write(data, 0, 1024))?;
        let d = qrx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| Error::Timeout("I/O queue connect"))?;
        d.result?.ok().map_err(|status| Error::Status {
            what: "I/O queue connect",
            status,
        })?;
        q.in_capsule = self.in_capsule;
        q.retarget(tx);
        Ok(q)
    }
}

fn empty_info() -> ControllerInfo {
    parse_controller(&[0u8; 4096])
}

fn parse_controller(b: &[u8]) -> ControllerInfo {
    ControllerInfo {
        mdts: b[77],
        ioccsz: pdu::le32(b, 1792),
    }
}
