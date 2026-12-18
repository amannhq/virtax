//! A storage server stopped under a machine that keeps writing: its disk is
//! served while the stop pushes, and unserved only for the moment between the
//! end of the push and the end of the server.

use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use vhost::vhost_user::message::VhostUserProtocolFeatures;
use vhost::vhost_user::{Frontend, VhostUserFrontend};
use vhost::{VhostBackend, VhostUserMemoryRegionInfo, VringConfigData};
use vm_memory::mmap::MmapRegion;
use vm_memory::{Bytes as _, FileOffset, GuestAddress, GuestMemoryMmap, GuestRegionMmap};
use vmm_sys_util::eventfd::EventFd;

use super::*;

const MEMORY: usize = 1 << 20;
const SIZE: u16 = 16;
const TABLE: u64 = 0x0;
const AVAILABLE: u64 = 0x1000;
const USED: u64 = 0x2000;
const HEADER: u64 = 0x10000;
const DATA: u64 = 0x11000;
const STATUS: u64 = 0x12000;
const NEXT: u16 = 1;
const WRITE: u16 = 2;
const VERSION_1: u64 = 1 << 32;
const OUT: u32 = 1;

fn memfd() -> File {
    // SAFETY: memfd_create takes a nul-terminated name and flags and returns a new descriptor.
    let fd = unsafe { libc::memfd_create(c"virtax-stall".as_ptr(), 0) };
    assert!(fd >= 0);
    // SAFETY: the descriptor was just created and nothing else owns it.
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(MEMORY as u64).expect("the memory is sized");
    file
}

fn descriptor(memory: &GuestMemoryMmap, index: u16, at: u64, len: u32, flags: u16, next: u16) {
    let base = TABLE + u64::from(index) * 16;
    memory.write_obj(at, GuestAddress(base)).expect("written");
    memory
        .write_obj(len, GuestAddress(base + 8))
        .expect("written");
    memory
        .write_obj(flags, GuestAddress(base + 12))
        .expect("written");
    memory
        .write_obj(next, GuestAddress(base + 14))
        .expect("written");
}

/// A machine that writes 4 KiB at a time through the disk's vhost-user
/// socket, one request after another, until a request is not answered
/// within a second: the times each was answered.
fn write_on(socket: &Path, writing: &AtomicBool) -> Vec<Instant> {
    let file = memfd();
    let region = MmapRegion::from_file(
        FileOffset::new(file.try_clone().expect("a copy"), 0),
        MEMORY,
    )
    .expect("mapped");
    let user = region.as_ptr() as u64;
    let memory = GuestMemoryMmap::from_regions(vec![
        GuestRegionMmap::new(region, GuestAddress(0)).expect("a region"),
    ])
    .expect("the memory");
    let mut frontend = Frontend::from_stream(UnixStream::connect(socket).expect("connected"), 1);
    frontend.set_owner().expect("owned");
    let protocol = vhost::vhost_user::VhostUserVirtioFeatures::PROTOCOL_FEATURES.bits();
    let offered = frontend.get_features().expect("features offered");
    assert_eq!(offered & (VERSION_1 | protocol), VERSION_1 | protocol);
    frontend
        .set_features(VERSION_1 | protocol)
        .expect("features");
    frontend
        .get_protocol_features()
        .expect("protocol features offered");
    frontend
        .set_protocol_features(VhostUserProtocolFeatures::CONFIG | VhostUserProtocolFeatures::MQ)
        .expect("protocol features");
    frontend
        .set_mem_table(&[VhostUserMemoryRegionInfo {
            guest_phys_addr: 0,
            memory_size: MEMORY as u64,
            userspace_addr: user,
            mmap_offset: 0,
            mmap_handle: file.as_raw_fd(),
        }])
        .expect("the memory table");
    frontend.set_vring_num(0, SIZE).expect("the ring's size");
    frontend
        .set_vring_addr(
            0,
            &VringConfigData {
                queue_max_size: SIZE,
                queue_size: SIZE,
                flags: 0,
                desc_table_addr: user + TABLE,
                used_ring_addr: user + USED,
                avail_ring_addr: user + AVAILABLE,
                log_addr: None,
            },
        )
        .expect("the ring");
    frontend.set_vring_base(0, 0).expect("the base");
    let call = EventFd::new(libc::EFD_NONBLOCK).expect("an eventfd");
    let kick = EventFd::new(0).expect("an eventfd");
    frontend.set_vring_call(0, &call).expect("call");
    frontend.set_vring_kick(0, &kick).expect("kick");
    frontend.set_vring_enable(0, true).expect("enabled");

    let mut answered = Vec::new();
    let mut sent: u16 = 0;
    while writing.load(Ordering::SeqCst) {
        let sector = u64::from(sent % 256) * 8;
        memory
            .write_obj(OUT, GuestAddress(HEADER))
            .expect("written");
        memory
            .write_obj(0u32, GuestAddress(HEADER + 4))
            .expect("written");
        memory
            .write_obj(sector, GuestAddress(HEADER + 8))
            .expect("written");
        memory
            .write_slice(&[sent as u8; 4096], GuestAddress(DATA))
            .expect("written");
        memory
            .write_obj(0xffu8, GuestAddress(STATUS))
            .expect("written");
        descriptor(&memory, 0, HEADER, 16, NEXT, 1);
        descriptor(&memory, 1, DATA, 4096, NEXT, 2);
        descriptor(&memory, 2, STATUS, 1, WRITE, 0);
        memory
            .write_obj(
                0u16,
                GuestAddress(AVAILABLE + 4 + u64::from(sent % SIZE) * 2),
            )
            .expect("written");
        sent = sent.wrapping_add(1);
        memory
            .write_obj(sent, GuestAddress(AVAILABLE + 2))
            .expect("written");
        if kick.write(1).is_err() {
            break;
        }
        let asked = Instant::now();
        let done = loop {
            let used: u16 = memory.read_obj(GuestAddress(USED + 2)).expect("read");
            if used == sent {
                break true;
            }
            if asked.elapsed() > Duration::from_secs(1) {
                break false;
            }
            std::thread::sleep(Duration::from_micros(200));
        };
        if !done {
            break;
        }
        let status: u8 = memory.read_obj(GuestAddress(STATUS)).expect("read");
        assert_eq!(status, 0, "a write is answered done");
        answered.push(Instant::now());
    }
    drop(frontend);
    answered
}

/// A machine writing through the storage server's stop: its disk is served
/// for the whole push (push_before_stop is a second here), and unserved only
/// from the push's end to the server's own end, not from the signal.
#[tokio::test]
async fn a_machine_writing_through_the_stop_is_served_for_the_whole_push() {
    let server = Server::start().await;
    let worker = server.talk().await;
    let answering = tokio::spawn(answer_everything(worker, 256 << 20));
    server
        .storage()
        .attach(AttachRequest {
            volume: "disk-stall".to_owned(),
            r#as: "data".to_owned(),
        })
        .await
        .expect("the disk is served");
    let socket = virtax_storage::vhost_socket(&server.blocks(), &"disk-stall".into());
    let writing = Arc::new(AtomicBool::new(true));
    let machine = std::thread::spawn({
        let (socket, writing) = (socket.clone(), Arc::clone(&writing));
        move || write_on(&socket, &writing)
    });
    tokio::time::sleep(Duration::from_millis(500)).await;

    let signalled = Instant::now();
    server.stop().await;
    let ended = Instant::now();
    writing.store(false, Ordering::SeqCst);
    let answered = machine.join().expect("the machine ran");
    answering.abort();

    let through: Vec<Instant> = answered
        .iter()
        .copied()
        .filter(|at| *at >= signalled)
        .collect();
    let last = *through.last().expect("writes answered after the signal");
    let longest = answered
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .max()
        .expect("writes");
    let served = last - signalled;
    let unserved = ended.saturating_duration_since(last);
    eprintln!(
        "stall at a stop: served {served:?} after the signal ({} writes), longest wait between two writes {longest:?}, unserved {unserved:?} before the server ended",
        through.len()
    );
    assert!(
        served >= Duration::from_millis(800),
        "the disk is served through the push: {served:?}"
    );
    assert!(
        longest < Duration::from_millis(500),
        "no write waits long while served: {longest:?}"
    );
    assert!(
        unserved < Duration::from_secs(1),
        "unserved only at the very end: {unserved:?}"
    );
}
