use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::command::lock;
use crate::pdu::{self, COMMON_HEADER, Header, IC_LEN, PduKind};

pub(crate) const NGUID: [u8; 16] = [0x91; 16];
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
}

impl Default for Options {
    fn default() -> Self {
        Self {
            size: 16 << 20,
            mdts: 0,
            zeroes: true,
            largest: 1 << 20,
        }
    }
}

pub(crate) struct State {
    options: Options,
    disk: Mutex<Vec<u8>>,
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
        let state = Arc::new(State {
            disk: Mutex::new(vec![0u8; options.size]),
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
        for _ in 0..paths {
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
                        let _ = serve(&state, stream);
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
        self.state
            .disk
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .resize(size, 0);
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
        lock(&self.state.disk)[at..at + len].to_vec()
    }
}

struct Pending {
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

fn controller_identity(o: &Options) -> Vec<u8> {
    let mut b = vec![0u8; pdu::IDENTIFY_DATA];
    b[24..34].copy_from_slice(b"virtaxfake");
    b[77] = o.mdts;
    let oncs: u16 = if o.zeroes { 1 << 3 } else { 0 };
    b[520..522].copy_from_slice(&oncs.to_le_bytes());
    b[1792..1796].copy_from_slice(&(((4096 + 64) / 16) as u32).to_le_bytes());
    b
}

fn namespace_identity(size: usize) -> Vec<u8> {
    let mut b = vec![0u8; pdu::IDENTIFY_DATA];
    b[0..8].copy_from_slice(&((size >> SHIFT) as u64).to_le_bytes());
    b[104..120].copy_from_slice(&NGUID);
    b[128 + 2] = SHIFT;
    b
}

fn serve(state: &Arc<State>, mut s: TcpStream) -> io::Result<()> {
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
                            0x01 => controller_identity(&state.options),
                            0x02 => {
                                let mut l = vec![0u8; pdu::IDENTIFY_DATA];
                                l[0..4].copy_from_slice(&1u32.to_le_bytes());
                                l
                            }
                            0x00 => namespace_identity(
                                state
                                    .disk
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                                    .len(),
                            ),
                            _ => vec![0u8; pdu::IDENTIFY_DATA],
                        };
                        send_data(&mut s, cid, &data, false)?;
                        respond(&mut s, cid, 0, 0)?;
                    }
                    (0x09, true) => respond(&mut s, cid, 0x0001_0001, 0)?,
                    (0x18, true) => respond(&mut s, cid, 0, 0)?,
                    (op, _) => {
                        if !io_command(state, &mut s, &mut pending, op, sqe, inline)? {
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
                    lock(&state.disk)[p.at..p.at + p.data.len()].copy_from_slice(&p.data);
                    respond(&mut s, cid, 0, 0)?;
                }
            }
            _ => return Err(io::Error::other("unexpected PDU")),
        }
    }
}

fn io_command(
    state: &Arc<State>,
    s: &mut TcpStream,
    pending: &mut HashMap<u16, Pending>,
    op: u8,
    sqe: &[u8],
    inline: &[u8],
) -> io::Result<bool> {
    let cid = pdu::le16(sqe, 2);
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
    match op {
        0x02 => {
            let data = lock(&state.disk)[at..at + len].to_vec();
            let success = n.is_multiple_of(2);
            send_data(s, cid, &data, success)?;
            if !success {
                respond(s, cid, 0, 0)?;
            }
        }
        0x01 if inline.len() == len => {
            lock(&state.disk)[at..at + len].copy_from_slice(inline);
            respond(s, cid, 0, 0)?;
        }
        0x01 => {
            pending.insert(
                cid,
                Pending {
                    at,
                    data: vec![0u8; len],
                    got: 0,
                },
            );
            r2t(s, cid, len)?;
        }
        0x08 => {
            state.zeroes.fetch_add(1, Ordering::SeqCst);
            lock(&state.disk)[at..at + len].fill(0);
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
