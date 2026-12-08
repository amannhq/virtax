use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::command::lock;
use crate::pdu::{self, AnaState, COMMON_HEADER, Header, IC_LEN, PduKind};

pub(crate) const NGUID: [u8; 16] = [0x91; 16];
/// The second namespace's, when there is one; its NSID is 2.
pub(crate) const NGUID_2: [u8; 16] = [0x92; 16];
const INVALID_NAMESPACE: u16 = 0x0b | (1 << 14);
pub(crate) const SHIFT: u8 = 9;
const H2C_LARGEST: u32 = 64 << 10;
const C2H_PIECE: usize = 128 << 10;
const DEPTH: u64 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trouble {
    Kill,
    Stall,
    Refuse(u16),
}

pub(crate) struct Options {
    pub size: usize,
    pub mdts: u8,
    pub zeroes: bool,
    pub largest: usize,
    /// Reports asymmetric access with this transition time, in seconds.
    pub ana: Option<u8>,
    /// Sets do-not-retry on its refusals for a path's sake.
    pub ana_dnr: bool,
    /// Has a second namespace, NSID 2, as large as the first.
    pub second: bool,
    /// The largest transfer of the controllers on each path, where it is not
    /// `mdts`.
    pub mdts_of: Vec<u8>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            size: 16 << 20,
            mdts: 0,
            zeroes: true,
            largest: 1 << 20,
            ana: None,
            ana_dnr: false,
            second: false,
            mdts_of: Vec::new(),
        }
    }
}

pub(crate) struct State {
    options: Options,
    disks: Mutex<Vec<Vec<u8>>>,
    access: Mutex<HashMap<(usize, u32), AnaState>>,
    detached: Mutex<HashSet<(usize, u32)>>,
    refusing: Mutex<HashMap<(usize, u32), u16>>,
    change: AtomicU64,
    pub log_reads: AtomicU64,
    /// I/O commands taken (not refused), by path and NSID.
    pub taken: Mutex<HashMap<(usize, u32), u64>>,
    /// I/O commands refused for their path's sake.
    pub refused: AtomicU64,
    commands: AtomicU64,
    troubles: Mutex<HashMap<u64, Trouble>>,
    pub largest_seen: AtomicUsize,
    pub too_large: AtomicU64,
    pub flushes: AtomicU64,
    pub zeroes: AtomicU64,
    pub admins: AtomicU64,
    pub queues: AtomicU64,
    down: AtomicBool,
    cntlid: AtomicU16,
    streams: Mutex<Vec<(bool, TcpStream)>>,
}

pub(crate) struct Fake {
    pub state: Arc<State>,
    pub paths: Vec<SocketAddr>,
}

impl Fake {
    pub fn start(options: Options, paths: usize) -> io::Result<Self> {
        let namespaces = if options.second { 2 } else { 1 };
        let state = Arc::new(State {
            disks: Mutex::new(vec![vec![0u8; options.size]; namespaces]),
            access: Mutex::new(HashMap::new()),
            detached: Mutex::new(HashSet::new()),
            refusing: Mutex::new(HashMap::new()),
            change: AtomicU64::new(0),
            log_reads: AtomicU64::new(0),
            taken: Mutex::new(HashMap::new()),
            refused: AtomicU64::new(0),
            options,
            commands: AtomicU64::new(0),
            troubles: Mutex::new(HashMap::new()),
            largest_seen: AtomicUsize::new(0),
            too_large: AtomicU64::new(0),
            flushes: AtomicU64::new(0),
            zeroes: AtomicU64::new(0),
            admins: AtomicU64::new(0),
            queues: AtomicU64::new(0),
            down: AtomicBool::new(false),
            cntlid: AtomicU16::new(1),
            streams: Mutex::new(Vec::new()),
        });
        let mut addrs = Vec::new();
        for path in 0..paths {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            addrs.push(listener.local_addr()?);
            let state = state.clone();
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    if state.down.load(Ordering::SeqCst) {
                        drop(stream);
                        continue;
                    }
                    let state = state.clone();
                    thread::spawn(move || {
                        let _ = serve(&state, path, stream);
                    });
                }
            });
        }
        Ok(Self {
            state,
            paths: addrs,
        })
    }

    /// Makes the namespace this many bytes, as a target does when a volume is
    /// made larger, or smaller.
    pub fn resize(&self, size: usize) {
        lock(&self.state.disks)[0].resize(size, 0);
    }

    /// Says namespace `nsid` is in `state` through the controllers of `path`.
    pub fn set_access(&self, path: usize, nsid: u32, state: AnaState) {
        lock(&self.state.access).insert((path, nsid), state);
        self.state.change.fetch_add(1, Ordering::SeqCst);
    }

    /// Refuses every command on namespace `nsid` through `path` with
    /// `status`, whatever its log says, or no longer.
    pub fn refuse_always(&self, path: usize, nsid: u32, status: Option<u16>) {
        match status {
            Some(status) => lock(&self.state.refusing).insert((path, nsid), status),
            None => lock(&self.state.refusing).remove(&(path, nsid)),
        };
    }

    /// Attaches namespace `nsid` to the controllers of `path`, or detaches it.
    pub fn attach(&self, path: usize, nsid: u32, attached: bool) {
        match attached {
            true => lock(&self.state.detached).remove(&(path, nsid)),
            false => lock(&self.state.detached).insert((path, nsid)),
        };
        self.state.change.fetch_add(1, Ordering::SeqCst);
    }

    pub fn taken(&self, path: usize, nsid: u32) -> u64 {
        lock(&self.state.taken)
            .get(&(path, nsid))
            .copied()
            .unwrap_or(0)
    }

    pub fn trouble(&self, nth: u64, trouble: Trouble) {
        let now = self.state.commands.load(Ordering::SeqCst);
        lock(&self.state.troubles).insert(now + nth, trouble);
    }

    pub fn kill_admins(&self) {
        for (admin, s) in lock(&self.state.streams).iter() {
            if *admin {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
    }

    pub fn set_down(&self, down: bool) {
        self.state.down.store(down, Ordering::SeqCst);
        if down {
            for (_, s) in lock(&self.state.streams).drain(..) {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
    }

    pub fn disk(&self, at: usize, len: usize) -> Vec<u8> {
        self.disk_of(1, at, len)
    }

    pub fn disk_of(&self, nsid: u32, at: usize, len: usize) -> Vec<u8> {
        lock(&self.state.disks)[nsid as usize - 1][at..at + len].to_vec()
    }
}

impl State {
    fn state_of(&self, path: usize, nsid: u32) -> AnaState {
        lock(&self.access)
            .get(&(path, nsid))
            .copied()
            .unwrap_or(AnaState::Optimized)
    }

    fn attached(&self, path: usize, nsid: u32) -> bool {
        let namespaces = lock(&self.disks).len() as u32;
        (1..=namespaces).contains(&nsid) && !lock(&self.detached).contains(&(path, nsid))
    }

    fn attached_to(&self, path: usize) -> Vec<u32> {
        let namespaces = lock(&self.disks).len() as u32;
        (1..=namespaces)
            .filter(|&nsid| self.attached(path, nsid))
            .collect()
    }

    /// The asymmetric access log as `path`'s controllers give it, one group
    /// per namespace, numbered as the namespace is.
    fn ana_log(&self, path: usize, groups_only: bool, len: usize) -> Vec<u8> {
        let attached = self.attached_to(path);
        let mut b = Vec::new();
        b.extend_from_slice(&self.change.load(Ordering::SeqCst).to_le_bytes());
        b.extend_from_slice(&(attached.len() as u16).to_le_bytes());
        b.resize(pdu::ANA_HEADER, 0);
        for nsid in attached {
            let mut d = vec![0u8; pdu::ANA_DESCRIPTOR];
            d[0..4].copy_from_slice(&nsid.to_le_bytes());
            d[4..8].copy_from_slice(&u32::from(!groups_only).to_le_bytes());
            d[16] = self.state_of(path, nsid).code();
            b.extend_from_slice(&d);
            if !groups_only {
                b.extend_from_slice(&nsid.to_le_bytes());
            }
        }
        b.resize(len, 0);
        b
    }

    /// The refusal a command on `nsid` through `path` gets for the path's
    /// sake, if any.
    fn refusal(&self, path: usize, nsid: u32) -> Option<u16> {
        if !self.attached(path, nsid) {
            return Some(INVALID_NAMESPACE);
        }
        if let Some(&status) = lock(&self.refusing).get(&(path, nsid)) {
            return Some(status);
        }
        self.options.ana?;
        let code = match self.state_of(path, nsid) {
            AnaState::Optimized | AnaState::NonOptimized => return None,
            AnaState::PersistentLoss => 0x01,
            AnaState::Inaccessible => 0x02,
            AnaState::Change => 0x03,
        };
        let dnr = if self.options.ana_dnr { 1 << 14 } else { 0 };
        Some((0x3 << 8) | code | dnr)
    }
}

struct Pending {
    nsid: u32,
    at: usize,
    data: Vec<u8>,
    got: usize,
}

fn respond(s: &mut TcpStream, cid: u16, result: u64, status: u16) -> io::Result<()> {
    let mut b = [0u8; 24];
    Header {
        kind: PduKind::CapsuleResp,
        flags: 0,
        hlen: 24,
        pdo: 0,
        plen: 24,
    }
    .encode(&mut b);
    b[8..16].copy_from_slice(&result.to_le_bytes());
    b[20..22].copy_from_slice(&cid.to_le_bytes());
    b[22..24].copy_from_slice(&(status << 1).to_le_bytes());
    s.write_all(&b)
}

fn send_data(s: &mut TcpStream, cid: u16, data: &[u8], success: bool) -> io::Result<()> {
    let pieces = data.len().div_ceil(C2H_PIECE).max(1);
    for (i, piece) in data.chunks(C2H_PIECE).enumerate() {
        let last = i + 1 == pieces;
        let flags = match (last, success) {
            (true, true) => 0x0c,
            (true, false) => 0x04,
            (false, _) => 0,
        };
        let mut b = vec![0u8; 24];
        Header {
            kind: PduKind::C2hData,
            flags,
            hlen: 24,
            pdo: 24,
            plen: (24 + piece.len()) as u32,
        }
        .encode(&mut b);
        b[8..10].copy_from_slice(&cid.to_le_bytes());
        b[12..16].copy_from_slice(&((i * C2H_PIECE) as u32).to_le_bytes());
        b[16..20].copy_from_slice(&(piece.len() as u32).to_le_bytes());
        b.extend_from_slice(piece);
        s.write_all(&b)?;
    }
    Ok(())
}

fn r2t(s: &mut TcpStream, cid: u16, len: usize) -> io::Result<()> {
    let mut b = vec![0u8; 24];
    Header {
        kind: PduKind::R2t,
        flags: 0,
        hlen: 24,
        pdo: 0,
        plen: 24,
    }
    .encode(&mut b);
    b[8..10].copy_from_slice(&cid.to_le_bytes());
    b[10..12].copy_from_slice(&cid.to_le_bytes());
    b[16..20].copy_from_slice(&(len as u32).to_le_bytes());
    s.write_all(&b)
}

fn controller_identity(o: &Options, path: usize) -> Vec<u8> {
    let mut b = vec![0u8; pdu::IDENTIFY_DATA];
    b[24..34].copy_from_slice(b"virtaxfake");
    b[77] = o.mdts_of.get(path).copied().unwrap_or(o.mdts);
    if let Some(anatt) = o.ana {
        let groups: u32 = if o.second { 2 } else { 1 };
        b[76] |= 1 << 3;
        b[342] = anatt;
        b[343] = 0x1f;
        b[344..348].copy_from_slice(&groups.to_le_bytes());
        b[348..352].copy_from_slice(&groups.to_le_bytes());
    }
    let oncs: u16 = if o.zeroes { 1 << 3 } else { 0 };
    b[520..522].copy_from_slice(&oncs.to_le_bytes());
    b[1792..1796].copy_from_slice(&(((4096 + 64) / 16) as u32).to_le_bytes());
    b
}

/// A namespace's identity through `path`: none where it is not attached, and,
/// with asymmetric access, its group and no size where the path does not
/// serve it.
fn namespace_identity(state: &State, path: usize, nsid: u32) -> Vec<u8> {
    let mut b = vec![0u8; pdu::IDENTIFY_DATA];
    if !state.attached(path, nsid) {
        return b;
    }
    let size = lock(&state.disks)[nsid as usize - 1].len();
    let serves = matches!(
        state.state_of(path, nsid),
        AnaState::Optimized | AnaState::NonOptimized
    );
    if state.options.ana.is_none() || serves {
        b[0..8].copy_from_slice(&((size >> SHIFT) as u64).to_le_bytes());
    }
    if state.options.ana.is_some() {
        b[92..96].copy_from_slice(&nsid.to_le_bytes());
    }
    let nguid = if nsid == 1 { NGUID } else { NGUID_2 };
    b[104..120].copy_from_slice(&nguid);
    b[128 + 2] = SHIFT;
    b
}

fn serve(state: &Arc<State>, path: usize, mut s: TcpStream) -> io::Result<()> {
    s.set_nodelay(true)?;
    let mut ic = [0u8; IC_LEN];
    s.read_exact(&mut ic)?;
    let mut answer = [0u8; IC_LEN];
    Header {
        kind: PduKind::IcResp,
        flags: 0,
        hlen: 128,
        pdo: 0,
        plen: 128,
    }
    .encode(&mut answer);
    answer[12..16].copy_from_slice(&H2C_LARGEST.to_le_bytes());
    s.write_all(&answer)?;
    let mut admin = false;
    let mut pending: HashMap<u16, Pending> = HashMap::new();
    loop {
        let mut common = [0u8; COMMON_HEADER];
        s.read_exact(&mut common)?;
        let header = Header::parse(&common).map_err(io::Error::other)?;
        let mut whole = common.to_vec();
        whole.resize(header.plen as usize, 0);
        s.read_exact(&mut whole[COMMON_HEADER..])?;
        match header.kind {
            PduKind::CapsuleCmd => {
                let sqe = &whole[8..72];
                let inline = &whole[usize::from(header.pdo.max(72))..];
                let cid = pdu::le16(sqe, 2);
                match (sqe[0], admin) {
                    (0x7f, _) => match sqe[4] {
                        0x01 => {
                            admin = pdu::le16(sqe, 42) == 0;
                            lock(&state.streams).push((admin, s.try_clone()?));
                            let cntlid = match admin {
                                true => {
                                    state.admins.fetch_add(1, Ordering::SeqCst);
                                    state.cntlid.fetch_add(1, Ordering::SeqCst)
                                }
                                false => {
                                    state.queues.fetch_add(1, Ordering::SeqCst);
                                    pdu::le16(inline, 16)
                                }
                            };
                            respond(&mut s, cid, u64::from(cntlid), 0)?;
                        }
                        0x04 => {
                            let value = match pdu::le32(sqe, 44) {
                                0x00 => (DEPTH - 1) | (1 << 24),
                                0x1c => 1,
                                _ => 0,
                            };
                            respond(&mut s, cid, value, 0)?;
                        }
                        _ => respond(&mut s, cid, 0, 0)?,
                    },
                    (0x06, true) => {
                        let data = match pdu::le32(sqe, 40) {
                            0x01 => controller_identity(&state.options, path),
                            0x02 => {
                                let mut l = vec![0u8; pdu::IDENTIFY_DATA];
                                for (i, nsid) in state.attached_to(path).into_iter().enumerate() {
                                    l[i * 4..i * 4 + 4].copy_from_slice(&nsid.to_le_bytes());
                                }
                                l
                            }
                            0x00 => namespace_identity(state, path, pdu::le32(sqe, 4)),
                            _ => vec![0u8; pdu::IDENTIFY_DATA],
                        };
                        send_data(&mut s, cid, &data, false)?;
                        respond(&mut s, cid, 0, 0)?;
                    }
                    (0x02, true) => {
                        let cdw10 = pdu::le32(sqe, 40);
                        let cdw11 = pdu::le32(sqe, 44);
                        let dwords = ((cdw10 >> 16) | ((cdw11 & 0xffff) << 16)) as usize + 1;
                        state.log_reads.fetch_add(1, Ordering::SeqCst);
                        match (cdw10 & 0xff, state.options.ana) {
                            (0x0c, Some(_)) => {
                                let log = state.ana_log(path, cdw10 & (1 << 8) != 0, dwords * 4);
                                send_data(&mut s, cid, &log, false)?;
                                respond(&mut s, cid, 0, 0)?;
                            }
                            _ => respond(&mut s, cid, 0, 0x02 | (1 << 14))?,
                        }
                    }
                    (0x09, true) => respond(&mut s, cid, 0x0001_0001, 0)?,
                    (0x18, true) => respond(&mut s, cid, 0, 0)?,
                    (op, _) => {
                        if !io_command(state, path, &mut s, &mut pending, op, sqe, inline)? {
                            return Ok(());
                        }
                    }
                }
            }
            PduKind::H2cData => {
                let cid = pdu::le16(&whole, 8);
                let offset = pdu::le32(&whole, 12) as usize;
                let len = pdu::le32(&whole, 16) as usize;
                let start = usize::from(header.pdo);
                let done = {
                    let p = pending
                        .get_mut(&cid)
                        .ok_or_else(|| io::Error::other("data for no write"))?;
                    p.data[offset..offset + len].copy_from_slice(&whole[start..start + len]);
                    p.got += len;
                    p.got == p.data.len()
                };
                if done && let Some(p) = pending.remove(&cid) {
                    lock(&state.disks)[p.nsid as usize - 1][p.at..p.at + p.data.len()]
                        .copy_from_slice(&p.data);
                    respond(&mut s, cid, 0, 0)?;
                }
            }
            _ => return Err(io::Error::other("unexpected PDU")),
        }
    }
}

#[allow(clippy::too_many_arguments, reason = "a test target's one dispatch")]
fn io_command(
    state: &Arc<State>,
    path: usize,
    s: &mut TcpStream,
    pending: &mut HashMap<u16, Pending>,
    op: u8,
    sqe: &[u8],
    inline: &[u8],
) -> io::Result<bool> {
    let cid = pdu::le16(sqe, 2);
    let nsid = pdu::le32(sqe, 4);
    let n = state.commands.fetch_add(1, Ordering::SeqCst) + 1;
    let lba = pdu::le64(sqe, 40) as usize;
    let blocks = (pdu::le32(sqe, 48) & 0xffff) as usize + 1;
    let (at, len) = (lba << SHIFT, blocks << SHIFT);
    let carried = match op {
        0x01 | 0x02 => len,
        _ => 0,
    };
    state.largest_seen.fetch_max(carried, Ordering::SeqCst);
    let largest = match state.options.mdts {
        0 => state.options.largest,
        m => 4096 << m,
    };
    if carried > largest {
        state.too_large.fetch_add(1, Ordering::SeqCst);
        return Ok(false);
    }
    let trouble = lock(&state.troubles).remove(&n);
    match trouble {
        Some(Trouble::Kill) => {
            let _ = s.shutdown(Shutdown::Both);
            return Ok(false);
        }
        Some(Trouble::Stall) => return Ok(true),
        Some(Trouble::Refuse(status)) => {
            respond(s, cid, 0, status)?;
            return Ok(true);
        }
        None => {}
    }
    if let Some(status) = state.refusal(path, nsid) {
        if status & 0x700 == 0x300 {
            state.refused.fetch_add(1, Ordering::SeqCst);
        }
        respond(s, cid, 0, status)?;
        return Ok(true);
    }
    *lock(&state.taken).entry((path, nsid)).or_default() += 1;
    let disk = nsid as usize - 1;
    match op {
        0x02 => {
            let data = lock(&state.disks)[disk][at..at + len].to_vec();
            let success = n.is_multiple_of(2);
            send_data(s, cid, &data, success)?;
            if !success {
                respond(s, cid, 0, 0)?;
            }
        }
        0x01 if inline.len() == len => {
            lock(&state.disks)[disk][at..at + len].copy_from_slice(inline);
            respond(s, cid, 0, 0)?;
        }
        0x01 => {
            pending.insert(
                cid,
                Pending {
                    nsid,
                    at,
                    data: vec![0u8; len],
                    got: 0,
                },
            );
            r2t(s, cid, len)?;
        }
        0x08 => {
            state.zeroes.fetch_add(1, Ordering::SeqCst);
            lock(&state.disks)[disk][at..at + len].fill(0);
            respond(s, cid, 0, 0)?;
        }
        0x00 => {
            state.flushes.fetch_add(1, Ordering::SeqCst);
            respond(s, cid, 0, 0)?;
        }
        _ => respond(s, cid, 0, 0x01 | (1 << 14))?,
    }
    Ok(true)
}
