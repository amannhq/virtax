use std::time::Instant;

use super::*;

/// The CPU time the queue thread named `name` has used, in clock ticks.
fn ticks_of(name: &str) -> Option<u64> {
    std::fs::read_dir("/proc/self/task").ok()?.find_map(|task| {
        let task = task.ok()?.path();
        let comm = std::fs::read_to_string(task.join("comm")).ok()?;
        (comm.trim() == name).then_some(())?;
        let stat = std::fs::read_to_string(task.join("stat")).ok()?;
        let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        Some(fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?)
    })
}

/// A guest that writes an available index no ring can reach, and kicks on, has
/// the queue say so once and take nothing; the queue does not spin, stops
/// when it is asked to, and serves again once it is set up again.
#[test]
fn a_ring_whose_available_index_is_out_of_reach_is_broken_until_it_is_set_up_again() {
    let file = memfd();
    let region =
        MmapRegion::from_file(FileOffset::new(file.try_clone().unwrap(), 0), MEMORY).unwrap();
    let user = region.as_ptr() as u64;
    let memory =
        GuestMemoryMmap::from_regions(vec![GuestRegionMmap::new(region, GuestAddress(0)).unwrap()])
            .unwrap();
    let block = Arc::new(Gated::default());
    block.open();
    let (ours, theirs) = UnixStream::pair().unwrap();
    let serving = std::thread::spawn({
        let block = block.clone();
        move || {
            serve(
                theirs,
                block,
                id("broken"),
                1,
                super::super::Around {
                    channel: &super::super::Channel::default(),
                    watcher: &watcher(),
                    volume: "broken",
                    mapped: &Arc::default(),
                },
            )
        }
    });
    let mut frontend = Frontend::from_stream(ours, 1);
    frontend.set_owner().unwrap();
    frontend.get_features().unwrap();
    let protocol = vhost::vhost_user::VhostUserVirtioFeatures::PROTOCOL_FEATURES.bits();
    frontend.set_features(VERSION_1 | protocol).unwrap();
    frontend.get_protocol_features().unwrap();
    frontend
        .set_protocol_features(VhostUserProtocolFeatures::CONFIG | VhostUserProtocolFeatures::MQ)
        .unwrap();
    frontend
        .set_mem_table(&[VhostUserMemoryRegionInfo {
            guest_phys_addr: 0,
            memory_size: MEMORY as u64,
            userspace_addr: user,
            mmap_offset: 0,
            mmap_handle: file.as_raw_fd(),
        }])
        .unwrap();
    let ring = VringConfigData {
        queue_max_size: SIZE,
        queue_size: SIZE,
        flags: 0,
        desc_table_addr: user + TABLE,
        used_ring_addr: user + USED,
        avail_ring_addr: user + AVAILABLE,
        log_addr: None,
    };
    let call = EventFd::new(0).unwrap();
    let kick = EventFd::new(0).unwrap();
    let set_up = |frontend: &mut Frontend| {
        frontend.set_vring_num(0, SIZE).unwrap();
        frontend.set_vring_addr(0, &ring).unwrap();
        frontend.set_vring_base(0, 0).unwrap();
        frontend.set_vring_call(0, &call).unwrap();
        frontend.set_vring_kick(0, &kick).unwrap();
        frontend.set_vring_enable(0, true).unwrap();
    };
    set_up(&mut frontend);

    memory
        .write_obj(SIZE + 7, GuestAddress(AVAILABLE + 2))
        .unwrap();
    kick.write(1).unwrap();
    let started = Instant::now();
    let before = loop {
        if let Some(ticks) = ticks_of("virtax-blk-q0") {
            break ticks;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the queue never started"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    for _ in 0..20 {
        kick.write(1).unwrap();
        std::thread::sleep(Duration::from_millis(25));
    }
    let after = ticks_of("virtax-blk-q0").expect("the queue still waits");
    assert!(
        after - before <= 5,
        "a broken ring spun its queue for {} ticks in half a second",
        after - before
    );
    assert_eq!(block.started.load(Ordering::SeqCst), 0, "nothing was taken");

    let (based, base) = channel();
    let stopping = std::thread::spawn(move || {
        let _ = based.send(frontend.get_vring_base(0));
        frontend
    });
    assert_eq!(
        base.recv_timeout(Duration::from_secs(5)).unwrap().unwrap(),
        0,
        "a broken queue stops when it is asked to, where it stood"
    );
    let mut frontend = stopping.join().unwrap();

    read_request(&memory, 0, 8);
    memory.write_obj(1u16, GuestAddress(AVAILABLE + 2)).unwrap();
    set_up(&mut frontend);
    kick.write(1).unwrap();
    let started = Instant::now();
    while memory.read_obj::<u16>(GuestAddress(USED + 2)).unwrap() < 1 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the queue set up again takes no request"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(frontend);
    serving.join().unwrap().unwrap();
}
