//! A layer handed in through the storage device by several writers at once:
//! the same as one handed in by one writer, page for page, and as fast as
//! the worker's memory takes it.

use std::time::Instant;

use virtax_host_module::{Control, CreateFailure, MemoryLayerName, PAGE, Storage};
use virtax_machine::Bytes;

use crate::common::{free_memory, layer, own, read_out};

const MIB: u64 = 1 << 20;

/// A byte of the made-up layer, at `at`.
fn byte_at(at: u64) -> u8 {
    let mixed = at.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (at >> 17);
    (mixed >> 29) as u8 | 1
}

/// A small random number generator, so that a failing layer can be made
/// again from its seed.
struct Random(u64);

impl Random {
    fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % most
    }
}

/// Stretches of bytes covering a layer of `size`, each written (true) or a
/// hole (false), with ends anywhere in a page, so that writers share pages.
fn stretches(seed: u64, size: u64) -> Vec<(u64, u64, bool)> {
    let mut random = Random(seed | 1);
    let mut stretches = Vec::new();
    let mut at = 0;
    while at < size {
        let length = (1 + random.below(300 * 1024)).min(size - at);
        stretches.push((at, length, random.below(8) != 0));
        at += length;
    }
    stretches
}

/// The pages the layer holds once the stretches are handed in: each page
/// with any written byte, its written bytes as `byte_at` and zeros else.
fn expected(stretches: &[(u64, u64, bool)], size: u64) -> Vec<(u64, Vec<u8>)> {
    let mut pages: Vec<Option<Vec<u8>>> = vec![None; (size / PAGE) as usize];
    for &(at, length, written) in stretches {
        if !written {
            continue;
        }
        for byte in at..at + length {
            let page = pages[(byte / PAGE) as usize].get_or_insert_with(|| vec![0; PAGE as usize]);
            page[(byte % PAGE) as usize] = byte_at(byte);
        }
    }
    (0..)
        .zip(pages)
        .filter_map(|(index, page)| page.map(|page| (index, page)))
        .collect()
}

/// A layer of `size` received and handed in by `writers` writers, the
/// written stretches dealt out among them in turn, then finished.
fn handed_in(
    control: &Control,
    storage: &Storage,
    name: &MemoryLayerName,
    size: u64,
    stretches: &[(u64, u64, bool)],
    writers: usize,
) {
    control
        .receive(name, Bytes(size))
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let incoming = storage
        .incoming(name)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let written: Vec<&(u64, u64, bool)> = stretches
        .iter()
        .filter(|(_, _, written)| *written)
        .collect();
    std::thread::scope(|scope| {
        for writer in 0..writers {
            let (incoming, written) = (&incoming, &written);
            scope.spawn(move || {
                for &&(at, length, _) in written.iter().skip(writer).step_by(writers) {
                    let bytes: Vec<u8> = (at..at + length).map(byte_at).collect();
                    incoming
                        .write(at, &bytes)
                        .expect("the test machine can do this");
                }
            });
        }
    });
    incoming.finish().expect("the test machine can do this");
}

/// A layer with holes, its stretches ending anywhere in a page, handed in
/// by four writers at once, holds page for page what one writer handing in
/// the same stretches makes, and that is the stretches' bytes, zeros where
/// a page was written only in part, and no page where nothing was written.
#[test]
#[ignore = "needs root and the host module loaded"]
fn a_layer_handed_in_by_several_writers_holds_what_one_writer_hands_in() {
    let control = Control::open().expect("the test machine can do this");
    let storage = Storage::open().expect("the test machine can do this");
    let run = std::process::id();
    let size = 64 * MIB;
    for seed in [1, 7, 1999] {
        let stretches = stretches(seed, size);
        let (one, four) = (
            layer(&format!("one-writer-{run}-{seed}")),
            layer(&format!("four-writers-{run}-{seed}")),
        );
        let want = expected(&stretches, size);
        let before = in_memory(&control);
        handed_in(&control, &storage, &one, size, &stretches, 1);
        assert_eq!(
            in_memory(&control) - before,
            want.len() as u64 * PAGE,
            "seed {seed}: each page laid by one writer is counted once"
        );
        handed_in(&control, &storage, &four, size, &stretches, 4);
        assert_eq!(
            in_memory(&control) - before,
            2 * want.len() as u64 * PAGE,
            "seed {seed}: and each laid by four writers"
        );
        let (by_one, by_four) = (read_out(&storage, &one), read_out(&storage, &four));
        assert_eq!(
            by_one.len(),
            want.len(),
            "seed {seed}: one writer laid the pages written"
        );
        assert!(
            by_one == want,
            "seed {seed}: one writer's layer holds the bytes written"
        );
        assert!(
            by_four == by_one,
            "seed {seed}: four writers' layer holds what one writer's does"
        );
        println!(
            "virtax-try: seed {seed}: {} stretches, {} pages written, the same by one writer and by four",
            stretches.len(),
            want.len()
        );
        for name in [&one, &four] {
            assert!(
                control
                    .forget(name)
                    .expect("the test machine can do this")
                    .is_ok()
            );
        }
        assert_eq!(
            in_memory(&control),
            before,
            "seed {seed}: and given back once"
        );
    }
}

fn in_memory(control: &Control) -> u64 {
    control
        .held()
        .expect("the test machine can do this")
        .in_memory
        .0
}

/// A write whose bytes cannot all be read from the caller lays only pages
/// whole, and a layer handed in only in part, or cut off, is no layer a
/// region can be made over; once finished, every page it holds is what was
/// written or zeros.
#[test]
#[ignore = "needs root and the host module loaded"]
fn a_hand_in_that_fails_or_is_cut_off_leaves_no_layer_to_run_on_and_no_stray_bytes() {
    let control = Control::open().expect("the test machine can do this");
    let storage = Storage::open().expect("the test machine can do this");
    let run = std::process::id();
    let name = layer(&format!("cut-off-{run}"));
    let size = 16 * PAGE;
    control
        .receive(&name, Bytes(size))
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let incoming = storage
        .incoming(&name)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    // SAFETY: a private anonymous mapping of four pages, owned here.
    let mapped = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            (4 * PAGE) as usize,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    assert_ne!(mapped, libc::MAP_FAILED);
    // SAFETY: the first three pages are mapped and writable.
    unsafe { std::ptr::write_bytes(mapped.cast::<u8>(), 0x5a, (3 * PAGE) as usize) };
    // SAFETY: the fourth page of the mapping, made unreadable.
    let protected = unsafe {
        libc::mprotect(
            mapped.cast::<u8>().add((3 * PAGE) as usize).cast(),
            PAGE as usize,
            libc::PROT_NONE,
        )
    };
    assert_eq!(protected, 0);
    // The write starts half way into a page and runs into the unreadable one.
    let from = (2 * PAGE + PAGE / 2) as usize;
    // SAFETY: the slice is only handed to the kernel, which reads it with copy_from_user and stops at the unreadable page.
    let bytes = unsafe {
        std::slice::from_raw_parts(mapped.cast::<u8>().add(from), (4 * PAGE) as usize - from)
    };
    let failed = incoming.write(5 * PAGE + PAGE / 2, bytes);
    assert_eq!(
        failed.map_err(|error| error.raw_os_error()),
        Err(Some(libc::EFAULT)),
        "a write that cannot read all its bytes fails"
    );
    let over = control
        .create(Bytes(size), std::slice::from_ref(&name), &own())
        .expect("the test machine can do this");
    assert!(
        matches!(over, Err(CreateFailure::LayerIncomplete(_))),
        "no region is made over a layer being handed in: {over:?}"
    );
    drop(incoming);
    let over = control
        .create(Bytes(size), std::slice::from_ref(&name), &own())
        .expect("the test machine can do this");
    assert!(
        matches!(over, Err(CreateFailure::LayerIncomplete(_))),
        "nor over one whose hand-in was cut off: {over:?}"
    );
    let incoming = storage
        .incoming(&name)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    incoming.finish().expect("the test machine can do this");
    for (index, page) in read_out(&storage, &name) {
        let written = (index == 5).then_some(PAGE / 2..PAGE);
        for (at, byte) in (0..).zip(&page) {
            let want = if written.as_ref().is_some_and(|range| range.contains(&at)) {
                0x5a
            } else {
                0
            };
            assert_eq!(
                *byte, want,
                "page {index} byte {at} is what was written or zero"
            );
        }
    }
    // SAFETY: the mapping was made above and is unmapped once.
    unsafe { libc::munmap(mapped, (4 * PAGE) as usize) };
    assert!(
        control
            .forget(&name)
            .expect("the test machine can do this")
            .is_ok()
    );
}

/// How fast a layer is handed in by 1, 2, 4 and 8 writers, each writing the
/// pool's pieces (1 MiB) in turn, as the storage server's bring does.
#[test]
#[ignore = "needs root and the host module loaded"]
fn a_layer_is_handed_in_faster_by_more_writers() {
    let control = Control::open().expect("the test machine can do this");
    let storage = Storage::open().expect("the test machine can do this");
    let run = std::process::id();
    let size = (free_memory() / 3).min(1024 * MIB) / MIB * MIB;
    let piece: Vec<u8> = (0..MIB).map(byte_at).collect();
    let mut rates = Vec::new();
    // The first hand-in, not counted, touches the memory the others use;
    // each count is then measured twice.
    for (round, writers) in [8u64, 1, 2, 4, 8, 1, 2, 4, 8].into_iter().enumerate() {
        let name = layer(&format!("faster-{run}-{round}"));
        control
            .receive(&name, Bytes(size))
            .expect("the test machine can do this")
            .expect("the test machine can do this");
        let incoming = storage
            .incoming(&name)
            .expect("the test machine can do this")
            .expect("the test machine can do this");
        let started = Instant::now();
        std::thread::scope(|scope| {
            for writer in 0..writers {
                let (incoming, piece) = (&incoming, &piece);
                scope.spawn(move || {
                    let mut at = writer * MIB;
                    while at < size {
                        incoming
                            .write(at, piece)
                            .expect("the test machine can do this");
                        at += writers * MIB;
                    }
                });
            }
        });
        incoming.finish().expect("the test machine can do this");
        let took = started.elapsed();
        let rate = size as f64 / took.as_secs_f64() / 1e9;
        assert!(
            control
                .forget(&name)
                .expect("the test machine can do this")
                .is_ok()
        );
        if round == 0 {
            continue;
        }
        rates.push((writers, rate));
        println!(
            "virtax-try: {} MiB handed in by {writers} writers in {:.1} ms: {rate:.1} GB/s",
            size / MIB,
            took.as_secs_f64() * 1000.0
        );
    }
    println!("virtax-try: handed in, GB/s by writers: {rates:?}");
}

/// Four pages of the caller's buffer, the fourth unreadable.
struct Faulting(*mut libc::c_void);

impl Faulting {
    fn new() -> Self {
        // SAFETY: a private anonymous mapping of four pages, owned here.
        let mapped = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                (4 * PAGE) as usize,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        assert_ne!(mapped, libc::MAP_FAILED);
        // SAFETY: the first three pages are mapped and writable.
        unsafe { std::ptr::write_bytes(mapped.cast::<u8>(), 0x5a, (3 * PAGE) as usize) };
        // SAFETY: the fourth page of the mapping, made unreadable.
        let protected = unsafe {
            libc::mprotect(
                mapped.cast::<u8>().add((3 * PAGE) as usize).cast(),
                PAGE as usize,
                libc::PROT_NONE,
            )
        };
        assert_eq!(protected, 0);
        Self(mapped)
    }

    /// The buffer from `from` up to the unreadable page and one page into it.
    fn from(&self, from: u64) -> &[u8] {
        // SAFETY: the slice is only handed to the kernel, which reads it with copy_from_user and stops at the unreadable page.
        unsafe {
            std::slice::from_raw_parts(
                self.0.cast::<u8>().add(from as usize),
                (4 * PAGE - from) as usize,
            )
        }
    }
}

impl Drop for Faulting {
    fn drop(&mut self) {
        // SAFETY: the mapping was made by new and is unmapped once.
        unsafe { libc::munmap(self.0, (4 * PAGE) as usize) };
    }
}

/// A write that runs into an unreadable page in the middle of a page of
/// the layer lays the pages it copied whole, and not the one it copied in
/// part: three pages here, the third ending a quarter into the layer's
/// fourth page.
#[test]
#[ignore = "needs root and the host module loaded"]
fn a_write_that_faults_in_the_middle_of_a_page_lays_only_the_pages_copied_whole() {
    let control = Control::open().expect("the test machine can do this");
    let storage = Storage::open().expect("the test machine can do this");
    let name = layer(&format!("mid-page-{}", std::process::id()));
    control
        .receive(&name, Bytes(16 * PAGE))
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let incoming = storage
        .incoming(&name)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let buffer = Faulting::new();
    let before = in_memory(&control);
    let failed = incoming.write(PAGE / 4, buffer.from(0));
    assert_eq!(
        failed.map_err(|error| error.raw_os_error()),
        Err(Some(libc::EFAULT)),
        "the write cannot read all its bytes"
    );
    let laid = control
        .holds(&name)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    assert_eq!(
        crate::common::pages(&laid),
        vec![(0, 3)],
        "the three pages copied whole are laid, the fourth, copied in part, is not"
    );
    assert_eq!(in_memory(&control) - before, 3 * PAGE, "and counted once");
    incoming.finish().expect("the test machine can do this");
    for (index, page) in read_out(&storage, &name) {
        for (at, byte) in (0..).zip(&page) {
            let want = if index * PAGE + at >= PAGE / 4 {
                0x5a
            } else {
                0
            };
            assert_eq!(*byte, want, "page {index} byte {at}");
        }
    }
    assert!(
        control
            .forget(&name)
            .expect("the test machine can do this")
            .is_ok()
    );
    assert_eq!(in_memory(&control), before);
}

/// A bring cut off and tried again: the layer is handed in again in full
/// over the pages the first try laid, and once finished holds every page
/// as written, each counted once.
#[test]
#[ignore = "needs root and the host module loaded"]
fn a_hand_in_tried_again_over_the_pages_laid_holds_every_page_once() {
    let control = Control::open().expect("the test machine can do this");
    let storage = Storage::open().expect("the test machine can do this");
    let name = layer(&format!("again-{}", std::process::id()));
    let size = 16 * MIB;
    let stretches = vec![(0, size, true)];
    let before = in_memory(&control);
    control
        .receive(&name, Bytes(size))
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    {
        let incoming = storage
            .incoming(&name)
            .expect("the test machine can do this")
            .expect("the test machine can do this");
        let half: Vec<u8> = (0..size / 2 + 100).map(byte_at).collect();
        incoming
            .write(0, &half)
            .expect("the test machine can do this");
    }
    let incoming = storage
        .incoming(&name)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    std::thread::scope(|scope| {
        for writer in 0..4u64 {
            let incoming = &incoming;
            scope.spawn(move || {
                let mut at = writer * MIB;
                while at < size {
                    let bytes: Vec<u8> = (at..at + MIB).map(byte_at).collect();
                    incoming
                        .write(at, &bytes)
                        .expect("the test machine can do this");
                    at += 4 * MIB;
                }
            });
        }
    });
    incoming.finish().expect("the test machine can do this");
    assert_eq!(
        in_memory(&control) - before,
        size,
        "every page counted once, those laid twice too"
    );
    assert!(
        read_out(&storage, &name) == expected(&stretches, size),
        "every page as written"
    );
    assert!(
        control
            .forget(&name)
            .expect("the test machine can do this")
            .is_ok()
    );
    assert_eq!(in_memory(&control), before);
}

/// A layer forgotten while a hand-in has it goes on taking writes until the
/// hand-in ends, and then every page it laid is given back.
#[test]
#[ignore = "needs root and the host module loaded"]
fn a_layer_forgotten_during_its_hand_in_gives_every_page_back_when_the_hand_in_ends() {
    let control = Control::open().expect("the test machine can do this");
    let storage = Storage::open().expect("the test machine can do this");
    let name = layer(&format!("forgotten-{}", std::process::id()));
    let size = 8 * MIB;
    let before = in_memory(&control);
    control
        .receive(&name, Bytes(size))
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let incoming = storage
        .incoming(&name)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let piece: Vec<u8> = (0..MIB).map(byte_at).collect();
    incoming
        .write(0, &piece)
        .expect("the test machine can do this");
    assert!(
        control
            .forget(&name)
            .expect("the test machine can do this")
            .is_ok()
    );
    incoming.write(MIB, &piece).expect("the hand-in goes on");
    assert_eq!(in_memory(&control) - before, 2 * MIB);
    drop(incoming);
    assert_eq!(in_memory(&control), before, "every page given back");
    assert_eq!(
        control.held().expect("the test machine can do this").layers,
        0
    );
}

/// A hand-in cut off, its pages then put away (the layer no longer being
/// filled): a later hand-in over them stops at the first page put away,
/// laying what came before it and doubling nothing; forgetting the layer
/// gives every page and slot back.
#[test]
#[ignore = "needs root and the host module loaded"]
fn a_hand_in_over_pages_put_away_stops_there_and_doubles_nothing() {
    let control = Control::open().expect("the test machine can do this");
    let storage = Storage::open().expect("the test machine can do this");
    let name = layer(&format!("put-away-{}", std::process::id()));
    let size = 32 * MIB;
    let file = crate::away::File::made("hand-in-over", 64 * MIB);
    let away = crate::away::put_away(&control, &file, 2 * size);
    control
        .receive(&name, Bytes(size))
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let whole: Vec<u8> = (0..size).map(byte_at).collect();
    {
        let incoming = storage
            .incoming(&name)
            .expect("the test machine can do this")
            .expect("the test machine can do this");
        incoming
            .write(0, &whole)
            .expect("the test machine can do this");
    }
    control
        .put_away(Some(&file.host()), Some(Bytes(4 * MIB)))
        .expect("the test machine can do this");
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    while control
        .held()
        .expect("the test machine can do this")
        .put_away
        .0
        < size / 2
    {
        assert!(
            Instant::now() < deadline,
            "the cut-off layer's pages put away"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    control
        .put_away(Some(&file.host()), Some(Bytes(2 * size)))
        .expect("the test machine can do this");
    let held = control.held().expect("the test machine can do this");
    let incoming = storage
        .incoming(&name)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let again = incoming.write(0, &whole);
    assert!(again.is_err(), "a hand-in over a page put away stops there");
    let now = control.held().expect("the test machine can do this");
    assert_eq!(
        now.in_memory.0 + now.put_away.0,
        held.in_memory.0 + held.put_away.0,
        "no page doubled: every page of the layer is in memory or put away, once"
    );
    drop(incoming);
    assert!(
        control
            .forget(&name)
            .expect("the test machine can do this")
            .is_ok()
    );
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while control
        .held()
        .expect("the test machine can do this")
        .put_away
        .0
        != 0
    {
        assert!(Instant::now() < deadline, "every slot given back");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(away);
    crate::away::stop_putting_away(&control);
}
