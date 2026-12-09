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
        handed_in(&control, &storage, &one, size, &stretches, 1);
        handed_in(&control, &storage, &four, size, &stretches, 4);
        let want = expected(&stretches, size);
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
    }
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
