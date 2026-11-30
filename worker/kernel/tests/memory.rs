use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::path::PathBuf;

use virtax_host_module::{
    Control, CreateFailure, ExportFailure, ForgetFailure, LayerIncomplete, Memory, MemoryLayerName,
    MemoryName, NoSuchLayer, OutgoingFailure, PAGE, Pages, Region, RegionName, RemoveFailure,
    Storage, Under,
};
use virtax_machine::{Bytes, HostFile};

const PAGES: u64 = 64;

struct Mapping {
    address: *mut u8,
    size: usize,
    memory: Memory,
}

impl Mapping {
    fn of(memory: Memory) -> Self {
        let size = usize::try_from(memory.size().0).expect("the test machine can do this");
        // SAFETY: a shared mapping of the memory's descriptor, which the mapping keeps open.
        let address = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                memory.file().as_raw_fd(),
                0,
            )
        };
        assert_ne!(
            address,
            libc::MAP_FAILED,
            "{}",
            std::io::Error::last_os_error()
        );
        Self {
            address: address.cast(),
            size,
            memory,
        }
    }

    fn page(&self, index: u64) -> &[u8] {
        let offset = usize::try_from(index * PAGE).expect("the test machine can do this");
        assert!(offset < self.size);
        // SAFETY: the page lies inside the live mapping.
        unsafe { std::slice::from_raw_parts(self.address.add(offset), PAGE as usize) }
    }

    fn write(&self, index: u64, byte: u8) {
        let offset = usize::try_from(index * PAGE).expect("the test machine can do this") + 100;
        // SAFETY: the byte lies inside the live, writable mapping.
        unsafe { self.address.add(offset).write_volatile(byte) };
    }

    fn frame(&self, index: u64) -> u64 {
        let first = self.page(index).as_ptr();
        // SAFETY: the byte lies inside the live mapping; reading it faults the page in.
        let _ = unsafe { first.read_volatile() };
        let mut pagemap = File::open("/proc/self/pagemap").expect("the test machine can do this");
        let virtual_page = (self.address as u64 + index * PAGE) / PAGE;
        pagemap
            .seek(SeekFrom::Start(virtual_page * 8))
            .expect("the test machine can do this");
        let mut entry = [0u8; 8];
        pagemap
            .read_exact(&mut entry)
            .expect("the test machine can do this");
        u64::from_le_bytes(entry) & ((1 << 55) - 1)
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the address and size are those mmap returned.
        unsafe { libc::munmap(self.address.cast(), self.size) };
    }
}

fn base_page(index: u64) -> Vec<u8> {
    let mut page = vec![index as u8 ^ 0x5a; PAGE as usize];
    page[..8].copy_from_slice(&index.to_le_bytes());
    page
}

fn layer(name: &str) -> MemoryLayerName {
    MemoryLayerName::try_from(name).expect("the test machine can do this")
}

fn memory(name: &str) -> MemoryName {
    MemoryName::try_from(name).expect("the test machine can do this")
}

fn own(region: &Region) -> MemoryLayerName {
    region.chain.own.clone()
}

fn pages(runs: &[Pages]) -> Vec<(u64, u64)> {
    runs.iter()
        .map(|run| (run.from.0 / PAGE, run.size.0 / PAGE))
        .collect()
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn layers_share_reads_and_keep_writes_apart() {
    let directory =
        PathBuf::from(std::env::var("VIRTAX_TRY_DIR").unwrap_or_else(|_| "/tmp".into()));
    let run = std::process::id();
    let base_path = directory.join(format!("virtax-base-{run}"));
    let base: Vec<u8> = (0..PAGES).flat_map(base_page).collect();
    std::fs::write(&base_path, &base).unwrap();
    let control = Control::open().unwrap();

    let base_layer = layer(&format!("base-{run}"));
    let base_file = HostFile::from(base_path.clone());
    assert_eq!(
        control.import(&base_layer, &base_file).unwrap(),
        Ok(base_layer.clone())
    );
    assert!(control.import(&base_layer, &base_file).unwrap().is_err());
    let missing = layer(&format!("missing-{run}"));
    assert_eq!(
        control
            .create(Bytes(PAGES * PAGE), &[base_layer.clone(), missing.clone()])
            .unwrap(),
        Err(CreateFailure::NoSuchLayer(NoSuchLayer {
            layer: missing.clone()
        }))
    );

    let first = control
        .create(Bytes(PAGES * PAGE), std::slice::from_ref(&base_layer))
        .unwrap()
        .unwrap();
    assert_eq!(first.chain.under, vec![Under::Provided(base_layer.clone())]);
    println!(
        "virtax-try: region {} is {} over {}",
        first.name,
        own(&first),
        base_layer
    );
    let first_memory = memory(&format!("first-{run}"));
    assert!(
        control
            .map(&first.name, &first_memory, Bytes(0))
            .unwrap()
            .is_ok()
    );
    let nowhere = RegionName::try_from(format!("nowhere-{run}")).unwrap();
    assert!(
        control
            .map(&nowhere, &first_memory, Bytes(0))
            .unwrap()
            .is_err()
    );
    assert!(
        Memory::take(&memory(&format!("unmade-{run}")))
            .unwrap()
            .is_err()
    );

    let mapping = Mapping::of(Memory::take(&first_memory).unwrap().unwrap());
    for index in 0..PAGES {
        assert_eq!(
            mapping.page(index),
            base_page(index),
            "page {index} reads from the base"
        );
    }
    assert_eq!(
        control.written(&first.name, first.size).unwrap().unwrap(),
        vec![]
    );
    println!("virtax-try: all {PAGES} pages read from the base, and none is written");

    let second = control
        .create(Bytes(PAGES * PAGE), std::slice::from_ref(&base_layer))
        .unwrap()
        .unwrap();
    let second_memory = memory(&format!("second-{run}"));
    control
        .map(&second.name, &second_memory, Bytes(0))
        .unwrap()
        .unwrap();
    let other = Mapping::of(Memory::take(&second_memory).unwrap().unwrap());
    let shared_frame = mapping.frame(3);
    assert_ne!(shared_frame, 0, "pagemap shows frames only to root");
    assert_eq!(shared_frame, other.frame(3));
    println!(
        "virtax-try: before writing, page 3 of both regions is the one frame {shared_frame:#x}"
    );

    for index in [3, 4, 10] {
        mapping.write(index, 0xee);
    }
    for index in 0..PAGES {
        let mut wanted = base_page(index);
        if [3, 4, 10].contains(&index) {
            wanted[100] = 0xee;
        }
        assert_eq!(mapping.page(index), wanted, "page {index}");
        assert_eq!(
            other.page(index),
            base_page(index),
            "the other region's page {index}"
        );
    }
    assert_ne!(mapping.frame(3), other.frame(3));
    assert_eq!(other.frame(3), shared_frame);
    assert_eq!(mapping.frame(5), other.frame(5));
    println!(
        "virtax-try: after writing, page 3 is frame {:#x} here and still {:#x} in the other region; page 5 is shared as {:#x}",
        mapping.frame(3),
        other.frame(3),
        mapping.frame(5)
    );
    assert_eq!(
        std::fs::read(&base_path).unwrap(),
        base,
        "the base file never changes"
    );
    println!("virtax-try: the base file is unchanged");

    let written = pages(&control.written(&first.name, first.size).unwrap().unwrap());
    assert_eq!(written, vec![(3, 2), (10, 1)]);
    println!("virtax-try: written says pages (first, count) {written:?}");
    assert_eq!(
        control.written(&first.name, first.size).unwrap().unwrap(),
        vec![]
    );
    mapping.write(10, 0xdd);
    mapping.write(11, 0xdd);
    let written = pages(&control.written(&first.name, first.size).unwrap().unwrap());
    assert_eq!(written, vec![(10, 2)]);
    println!("virtax-try: asked again it says nothing, and after two more writes {written:?}");

    let frozen = control.freeze(&first.name).unwrap().unwrap();
    let shared = own(&first);
    assert_eq!(
        frozen.chain.under,
        vec![
            Under::Provided(base_layer.clone()),
            Under::Shared(shared.clone())
        ]
    );
    mapping.write(20, 0xcc);
    mapping.write(3, 0xcc);
    assert_eq!(mapping.page(20)[100], 0xcc);
    assert_eq!(mapping.page(4)[100], 0xee);
    assert_eq!(
        pages(&control.written(&first.name, first.size).unwrap().unwrap()),
        vec![(3, 1), (20, 1)]
    );
    println!(
        "virtax-try: frozen: {} is shared now, writes go to {}",
        shared,
        own(&frozen)
    );

    let exported_path = directory.join(format!("virtax-snapshot-{run}"));
    let exported = HostFile::from(exported_path.clone());
    assert_eq!(
        control.export(&shared, &exported).unwrap(),
        Ok(shared.clone())
    );
    assert!(matches!(
        control.export(&own(&frozen), &exported).unwrap(),
        Err(ExportFailure::NotShared(_))
    ));
    assert!(matches!(
        control.export(&missing, &exported).unwrap(),
        Err(ExportFailure::NoSuchLayer(_))
    ));
    let snapshot = layer(&format!("snapshot-{run}"));
    control.import(&snapshot, &exported).unwrap().unwrap();
    let third = control
        .create(Bytes(PAGES * PAGE), &[base_layer.clone(), snapshot.clone()])
        .unwrap()
        .unwrap();
    let third_memory = memory(&format!("third-{run}"));
    control
        .map(&third.name, &third_memory, Bytes(0))
        .unwrap()
        .unwrap();
    let restored = Mapping::of(Memory::take(&third_memory).unwrap().unwrap());
    for index in 0..PAGES {
        let mut wanted = base_page(index);
        match index {
            3 | 4 => wanted[100] = 0xee,
            10 | 11 => wanted[100] = 0xdd,
            _ => {}
        }
        assert_eq!(restored.page(index), wanted, "restored page {index}");
    }
    println!(
        "virtax-try: exported {} to a file of {} bytes, imported it as {} over the base: it reads what was written before the freeze",
        shared,
        std::fs::metadata(&exported_path).unwrap().len(),
        snapshot
    );

    let empty = control.create(Bytes(4 * PAGE), &[]).unwrap().unwrap();
    let empty_memory = memory(&format!("empty-{run}"));
    control
        .map(&empty.name, &empty_memory, Bytes(0))
        .unwrap()
        .unwrap();
    let blank = Mapping::of(Memory::take(&empty_memory).unwrap().unwrap());
    assert!(blank.page(1).iter().all(|byte| *byte == 0));
    blank.write(1, 7);
    assert_eq!(blank.page(1)[100], 7);
    println!("virtax-try: a region over nothing starts empty");

    drop((mapping, other, restored, blank));
    for region in [&first, &second, &third, &empty] {
        assert_eq!(
            control.remove(&region.name).unwrap(),
            Ok(region.name.clone())
        );
    }
    for layer in [&snapshot, &shared, &base_layer] {
        assert_eq!(control.forget(layer).unwrap(), Ok(layer.clone()));
    }
    std::fs::remove_file(&base_path).unwrap();
    std::fs::remove_file(&exported_path).unwrap();
}

fn threads() -> usize {
    std::env::var("VIRTAX_TRY_THREADS")
        .ok()
        .and_then(|threads| threads.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, std::num::NonZero::get))
}

fn try_directory() -> PathBuf {
    PathBuf::from(std::env::var("VIRTAX_TRY_DIR").unwrap_or_else(|_| "/tmp".into()))
}

struct Shared(*mut u8);

// SAFETY: the threads that share the address touch only pages of a live mapping, through volatile reads and writes.
unsafe impl Sync for Shared {}

// SAFETY: as for Sync: the address is of a mapping that outlives the threads it is sent to.
unsafe impl Send for Shared {}

impl Shared {
    fn read(&self, index: u64) -> u8 {
        let offset = usize::try_from(index * PAGE).expect("the test machine can do this");
        // SAFETY: the page lies inside the live mapping.
        unsafe { self.0.add(offset).read_volatile() }
    }

    fn write(&self, index: u64, byte: u8) {
        let offset = usize::try_from(index * PAGE).expect("the test machine can do this") + 100;
        // SAFETY: the byte lies inside the live, writable mapping.
        unsafe { self.0.add(offset).write_volatile(byte) };
    }
}

fn timed(what: &str, pages: u64, work: impl FnOnce()) {
    let started = std::time::Instant::now();
    work();
    let took = started.elapsed();
    println!(
        "virtax-try: {what}: {pages} faults in {:.1} ms, {:.0} faults/s",
        took.as_secs_f64() * 1000.0,
        pages as f64 / took.as_secs_f64()
    );
}

fn striped(threads: usize, mappings: &[&Mapping], pages: u64, each: impl Fn(&Shared, u64) + Sync) {
    let shared: Vec<Shared> = mappings
        .iter()
        .map(|mapping| Shared(mapping.address))
        .collect();
    std::thread::scope(|scope| {
        for thread in 0..threads {
            let memory = &shared[thread % shared.len()];
            let per_memory = threads.div_ceil(shared.len()).max(1) as u64;
            let stripe = (thread / shared.len()) as u64;
            let length = pages.div_ceil(per_memory);
            let each = &each;
            scope.spawn(move || {
                for index in stripe * length..((stripe + 1) * length).min(pages) {
                    each(memory, index);
                }
            });
        }
    });
}

fn free_memory() -> u64 {
    let meminfo = std::fs::read_to_string("/proc/meminfo").expect("the test machine can do this");
    meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemFree:"))
        .and_then(|value| {
            value
                .trim()
                .trim_end_matches("kB")
                .trim()
                .parse::<u64>()
                .ok()
        })
        .expect("the test machine can do this")
        * 1024
}

fn mapped(control: &Control, size: u64, over: &[MemoryLayerName], name: &str) -> (Region, Mapping) {
    let region = control
        .create(Bytes(size * PAGE), over)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let name = memory(name);
    control
        .map(&region.name, &name, Bytes(0))
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    (
        region,
        Mapping::of(
            Memory::take(&name)
                .expect("the test machine can do this")
                .expect("the test machine can do this"),
        ),
    )
}

fn removed(control: &Control, made: Vec<(Region, Mapping)>) {
    for (region, mapping) in made {
        drop(mapping);
        assert_eq!(
            control
                .remove(&region.name)
                .expect("the test machine can do this"),
            Ok(region.name.clone())
        );
    }
}

struct Base {
    path: PathBuf,
    layer: MemoryLayerName,
}

impl Base {
    fn imported(control: &Control, label: &str, pages: u64) -> Self {
        let run = std::process::id();
        let path = try_directory().join(format!("virtax-{label}-{run}"));
        let bytes: Vec<u8> = (0..pages).flat_map(base_page).collect();
        std::fs::write(&path, &bytes).expect("the test machine can do this");
        let layer = layer(&format!("{label}-{run}"));
        control
            .import(&layer, &HostFile::from(path.clone()))
            .expect("the test machine can do this")
            .expect("the test machine can do this");
        Self { path, layer }
    }

    fn forgotten(self, control: &Control) {
        assert_eq!(
            control
                .forget(&self.layer)
                .expect("the test machine can do this"),
            Ok(self.layer.clone())
        );
        std::fs::remove_file(&self.path).expect("the test machine can do this");
    }
}

fn stamped(index: u64, byte: u8) -> Vec<u8> {
    let mut page = base_page(index);
    page[100] = byte;
    page
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn faults_scale_across_threads_and_memories() {
    let stress: u64 = std::env::var("VIRTAX_TRY_PAGES")
        .ok()
        .and_then(|pages| pages.parse().ok())
        .unwrap_or(16384);
    let run = std::process::id();
    let control = Control::open().unwrap();
    let before = free_memory();
    let base = Base::imported(&control, "stress", stress);
    let threads = threads();
    println!("virtax-try: {threads} threads");
    let made = |count: usize, label: &str, over: &[MemoryLayerName]| -> Vec<(Region, Mapping)> {
        (0..count)
            .map(|index| mapped(&control, stress, over, &format!("{label}-{index}-{run}")))
            .collect()
    };
    let under = std::slice::from_ref(&base.layer);
    for count in [1, 4] {
        let made = made(count, &format!("stress{count}"), under);
        let mappings: Vec<&Mapping> = made.iter().map(|(_, mapping)| mapping).collect();
        let pages = stress * count as u64;
        timed(
            &format!("{count} memories, read faults from the base"),
            pages,
            || {
                striped(threads, &mappings, stress, |memory, index| {
                    assert_eq!(memory.read(index), index as u8);
                });
            },
        );
        timed(
            &format!("{count} memories, copy-on-write over a read page"),
            pages,
            || {
                striped(threads, &mappings, stress, |memory, index| {
                    memory.write(index, 0xa5)
                });
            },
        );
        for mapping in &mappings {
            for index in 0..stress {
                assert_eq!(mapping.page(index), stamped(index, 0xa5), "page {index}");
            }
        }
        removed(&control, made);
    }
    for count in [1, 4] {
        let made = made(count, &format!("fresh{count}"), under);
        let mappings: Vec<&Mapping> = made.iter().map(|(_, mapping)| mapping).collect();
        timed(
            &format!("{count} memories, first touch is a write over the base"),
            stress * count as u64,
            || {
                striped(threads, &mappings, stress, |memory, index| {
                    memory.write(index, 0x3c)
                });
            },
        );
        removed(&control, made);
    }
    for count in [1, 4] {
        let made = made(count, &format!("empty{count}"), &[]);
        let mappings: Vec<&Mapping> = made.iter().map(|(_, mapping)| mapping).collect();
        timed(
            &format!("{count} memories, writes over nothing"),
            stress * count as u64,
            || {
                striped(threads, &mappings, stress, |memory, index| {
                    memory.write(index, 0x3c)
                });
            },
        );
        removed(&control, made);
    }
    base.forgotten(&control);
    let after = free_memory();
    println!(
        "virtax-try: free memory before {} MiB, after everything is removed {} MiB",
        before >> 20,
        after >> 20
    );
}

fn quiet() -> bool {
    std::env::var_os("VIRTAX_TRY_QUIET").is_some()
}

fn cycle(control: &Control, storage: &Storage, round: u32) {
    const CYCLED: u64 = 16384;
    let run = std::process::id();
    let base = Base::imported(control, &format!("cycle{round}"), 64);
    let made: Vec<(Region, Mapping)> = (0..4)
        .map(|index| {
            mapped(
                control,
                CYCLED,
                std::slice::from_ref(&base.layer),
                &format!("cycle-{round}-{index}-{run}"),
            )
        })
        .collect();
    for (_, mapping) in &made {
        for index in 0..CYCLED {
            mapping.write(index, 1);
        }
    }
    let frozen = control
        .freeze(&made[0].0.name)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let Some(Under::Shared(shared)) = frozen.chain.under.last().cloned() else {
        panic!("a frozen layer is shared")
    };
    let out = read_out(storage, &shared);
    let received = layer(&format!("cycled-{round}-{run}"));
    control
        .receive(&received, Bytes(CYCLED * PAGE))
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let incoming = storage
        .incoming(&received)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    for (index, page) in &out {
        incoming
            .write(index * PAGE, page)
            .expect("the test machine can do this");
    }
    incoming.finish().expect("the test machine can do this");
    removed(control, made);
    for layer in [&received, &shared] {
        assert_eq!(
            control.forget(layer).expect("the test machine can do this"),
            Ok(layer.clone())
        );
    }
    base.forgotten(control);
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn nothing_is_left_once_everything_is_removed() {
    let control = Control::open().unwrap();
    let storage = Storage::open().unwrap();
    cycle(&control, &storage, 0);
    cycle(&control, &storage, 1);
    let first = settled_free_memory();
    let mut last = first;
    for round in 2..9 {
        cycle(&control, &storage, round);
        last = settled_free_memory();
        println!(
            "virtax-try: after round {round} free memory is {} MiB",
            last >> 20
        );
    }
    println!(
        "virtax-try: 9 rounds of 4 regions of 64 MiB written, frozen, read out, received and removed: free memory {} MiB after the second, {} MiB after the last",
        first >> 20,
        last >> 20
    );
    if quiet() {
        assert!(
            last + (64 << 20) >= first,
            "nothing is left once everything is removed"
        );
    }
}

fn settled_free_memory() -> u64 {
    if quiet() {
        let _ = std::fs::write("/proc/sys/vm/drop_caches", "3");
    }
    free_memory()
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn a_write_through_one_mapping_is_seen_through_every_other() {
    const RACED: u64 = 4096;
    let run = std::process::id();
    let control = Control::open().unwrap();
    let base = Base::imported(&control, "raced", RACED);
    let threads = threads().max(2);
    for round in 0..4u8 {
        let name = format!("raced-{round}-{run}");
        let (region, writer) = mapped(&control, RACED, std::slice::from_ref(&base.layer), &name);
        let reader = Mapping::of(Memory::take(&memory(&name)).unwrap().unwrap());
        let stop = std::sync::atomic::AtomicBool::new(false);
        let byte = 0x80 | round;
        std::thread::scope(|scope| {
            let readers: Vec<_> = (0..threads / 2)
                .map(|thread| {
                    let reader = Shared(reader.address);
                    let stop = &stop;
                    scope.spawn(move || {
                        let mut index = thread as u64;
                        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                            let _ = reader.read(index % RACED);
                            index += 7;
                        }
                    })
                })
                .collect();
            striped(threads - threads / 2, &[&writer], RACED, |memory, index| {
                memory.write(index, byte)
            });
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            for reader in readers {
                reader.join().unwrap();
            }
        });
        for index in 0..RACED {
            assert_eq!(
                reader.page(index),
                stamped(index, byte),
                "round {round}, page {index}"
            );
        }
        drop(reader);
        removed(&control, vec![(region, writer)]);
    }
    println!(
        "virtax-try: 4 rounds of {RACED} pages written through one mapping while {} threads read through another: every write is seen",
        threads / 2
    );
    base.forgotten(&control);
}

fn read_out(storage: &Storage, layer: &MemoryLayerName) -> Vec<(u64, Vec<u8>)> {
    let outgoing = storage
        .outgoing(layer)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let mut pages = Vec::new();
    for run in outgoing.pages().expect("the test machine can do this") {
        let mut bytes = vec![0; usize::try_from(run.size.0).expect("the test machine can do this")];
        outgoing
            .read(run.from.0, &mut bytes)
            .expect("the test machine can do this");
        for (offset, page) in bytes.chunks(PAGE as usize).enumerate() {
            pages.push((run.from.0 / PAGE + offset as u64, page.to_vec()));
        }
    }
    pages
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn freeze_and_written_hold_while_threads_write() {
    const BUSY: u64 = 4096;
    let run = std::process::id();
    let control = Control::open().unwrap();
    let storage = Storage::open().unwrap();
    let base = Base::imported(&control, "busy", BUSY);
    let threads = threads();
    let (region, mapping) = mapped(
        &control,
        BUSY,
        std::slice::from_ref(&base.layer),
        &format!("busy-{run}"),
    );
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mut frozen = Vec::new();
    let mut reported = std::collections::BTreeSet::new();
    let passes: Vec<u8> = std::thread::scope(|scope| {
        let writers: Vec<_> = (0..threads)
            .map(|thread| {
                let memory = Shared(mapping.address);
                let stop = &stop;
                scope.spawn(move || {
                    let length = BUSY.div_ceil(threads as u64);
                    let pages = thread as u64 * length..((thread as u64 + 1) * length).min(BUSY);
                    let mut pass = 0u8;
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        pass = pass.wrapping_add(1);
                        for index in pages.clone() {
                            memory.write(index, pass);
                        }
                    }
                    pass
                })
            })
            .collect();
        for _ in 0..3 {
            std::thread::sleep(std::time::Duration::from_millis(30));
            for run in control.written(&region.name, region.size).unwrap().unwrap() {
                reported.extend(run.from.0 / PAGE..(run.from.0 + run.size.0) / PAGE);
            }
            let shared = control
                .freeze(&region.name)
                .unwrap()
                .unwrap()
                .chain
                .under
                .last()
                .cloned()
                .unwrap();
            let Under::Shared(shared) = shared else {
                panic!("a frozen layer is shared")
            };
            let first = read_out(&storage, &shared);
            let held = control.holds(&shared).unwrap().unwrap();
            frozen.push((shared, first, held));
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        writers
            .into_iter()
            .map(|writer| writer.join().unwrap())
            .collect()
    });
    for (shared, first, held) in &frozen {
        assert!(!first.is_empty());
        assert_eq!(
            &read_out(&storage, shared),
            first,
            "{shared} never changes once frozen"
        );
        assert_eq!(&control.holds(shared).unwrap().unwrap(), held);
    }
    println!(
        "virtax-try: froze 3 times while {threads} threads wrote; each frozen layer read out the same before and after the writes went on"
    );
    for run in control.written(&region.name, region.size).unwrap().unwrap() {
        reported.extend(run.from.0 / PAGE..(run.from.0 + run.size.0) / PAGE);
    }
    assert_eq!(
        reported.len() as u64,
        BUSY,
        "every page written was reported"
    );
    let length = BUSY.div_ceil(threads as u64);
    for index in 0..BUSY {
        let pass = passes[usize::try_from(index / length).unwrap()];
        assert_eq!(mapping.page(index), stamped(index, pass), "page {index}");
    }
    assert_eq!(
        control.written(&region.name, region.size).unwrap().unwrap(),
        vec![]
    );
    for index in 0..BUSY {
        mapping.write(index, 0x11);
    }
    assert_eq!(
        pages(&control.written(&region.name, region.size).unwrap().unwrap()),
        vec![(0, BUSY)],
        "no page was left writable unseen"
    );
    println!(
        "virtax-try: written saw every page while they were written, and afterwards none was left writable unseen"
    );
    let last = control.freeze(&region.name).unwrap().unwrap().chain.under;
    assert_eq!(last.len(), 5);
    removed(&control, vec![(region, mapping)]);
    let Some(Under::Shared(fourth)) = last.last() else {
        panic!("a frozen layer is shared")
    };
    assert_eq!(control.forget(fourth).unwrap(), Ok(fourth.clone()));
    for (shared, _, _) in frozen {
        assert_eq!(control.forget(&shared).unwrap(), Ok(shared.clone()));
    }
    base.forgotten(&control);
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn chains_three_and_four_deep_read_through_every_layer() {
    let run = std::process::id();
    let control = Control::open().unwrap();
    let base = Base::imported(&control, "deep", PAGES);
    let (first, writes) = mapped(
        &control,
        PAGES,
        std::slice::from_ref(&base.layer),
        &format!("deep-a-{run}"),
    );
    writes.write(1, 0xa1);
    writes.write(2, 0xa1);
    let Some(Under::Shared(a)) = control
        .freeze(&first.name)
        .unwrap()
        .unwrap()
        .chain
        .under
        .last()
        .cloned()
    else {
        panic!("a frozen layer is shared")
    };
    removed(&control, vec![(first, writes)]);

    let (second, writes) = mapped(
        &control,
        PAGES,
        &[base.layer.clone(), a.clone()],
        &format!("deep-b-{run}"),
    );
    assert_eq!(writes.page(1), stamped(1, 0xa1));
    writes.write(2, 0xb2);
    writes.write(3, 0xb2);
    let frozen = control.freeze(&second.name).unwrap().unwrap();
    assert_eq!(frozen.chain.under.len(), 3);
    let Some(Under::Shared(b)) = frozen.chain.under.last().cloned() else {
        panic!("a frozen layer is shared")
    };
    writes.write(4, 0xb4);
    let Some(Under::Shared(c)) = control
        .freeze(&second.name)
        .unwrap()
        .unwrap()
        .chain
        .under
        .last()
        .cloned()
    else {
        panic!("a frozen layer is shared")
    };

    let over = [base.layer.clone(), a.clone(), b.clone(), c.clone()];
    let (third, reads) = mapped(&control, PAGES, &over, &format!("deep-c-{run}"));
    assert_eq!(third.chain.under.len(), 4);
    for index in 0..PAGES {
        let wanted = match index {
            1 => stamped(1, 0xa1),
            2 => stamped(2, 0xb2),
            3 => stamped(3, 0xb2),
            4 => stamped(4, 0xb4),
            _ => base_page(index),
        };
        assert_eq!(
            reads.page(index),
            wanted,
            "page {index} of a region 5 layers deep"
        );
    }
    reads.write(2, 0xc2);
    assert_eq!(reads.page(2), stamped(2, 0xc2));
    assert_eq!(
        writes.page(2),
        stamped(2, 0xb2),
        "a write stays in its own region"
    );
    assert_eq!(
        pages(&control.holds(&b).unwrap().unwrap()),
        vec![(2, 2)],
        "a shared layer holds only what was written into it"
    );
    assert_eq!(pages(&control.holds(&c).unwrap().unwrap()), vec![(4, 1)]);
    assert_eq!(
        pages(&control.holds(&third.chain.own).unwrap().unwrap()),
        vec![(2, 1)]
    );
    println!(
        "virtax-try: a region over base, {a}, {b} and {c} reads each page from the highest layer that has it"
    );

    let (fourth, mut fifth) = (
        mapped(
            &control,
            PAGES,
            &[base.layer.clone(), a.clone()],
            &format!("deep-d-{run}"),
        ),
        mapped(
            &control,
            PAGES,
            &[base.layer.clone(), a.clone(), b.clone()],
            &format!("deep-e-{run}"),
        ),
    );
    assert_eq!(fourth.1.page(2), stamped(2, 0xa1));
    assert_eq!(fifth.1.page(2), stamped(2, 0xb2));
    fifth.1.write(5, 0xe5);
    fifth.0 = control.freeze(&fifth.0.name).unwrap().unwrap();
    let Some(Under::Shared(e)) = fifth.0.chain.under.last().cloned() else {
        panic!("a frozen layer is shared")
    };
    removed(
        &control,
        vec![(third, reads), fourth, fifth, (second, writes)],
    );
    for layer in [&e, &c, &b, &a] {
        assert_eq!(control.forget(layer).unwrap(), Ok(layer.clone()));
    }
    base.forgotten(&control);
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn remove_and_forget_give_up_only_what_nothing_uses() {
    let run = std::process::id();
    let control = Control::open().unwrap();
    let base = Base::imported(&control, "given", PAGES);
    let nowhere = RegionName::try_from(format!("nowhere-{run}")).unwrap();
    assert!(matches!(
        control.remove(&nowhere).unwrap(),
        Err(RemoveFailure::NoSuchRegion(_))
    ));
    let missing = layer(&format!("missing-{run}"));
    assert!(matches!(
        control.forget(&missing).unwrap(),
        Err(ForgetFailure::NoSuchLayer(_))
    ));

    let name = memory(&format!("given-{run}"));
    let low = control
        .create(Bytes(PAGES * PAGE), std::slice::from_ref(&base.layer))
        .unwrap()
        .unwrap();
    let high = control
        .create(Bytes(PAGES * PAGE), std::slice::from_ref(&base.layer))
        .unwrap()
        .unwrap();
    control.map(&low.name, &name, Bytes(0)).unwrap().unwrap();
    control
        .map(&high.name, &name, Bytes(4 * PAGES * PAGE))
        .unwrap()
        .unwrap();
    let taken = Memory::take(&name).unwrap().unwrap();
    assert_eq!(taken.size(), Bytes(5 * PAGES * PAGE));
    let mapping = Mapping::of(taken);
    mapping.write(4 * PAGES + 1, 0x77);
    assert!(matches!(
        control.remove(&low.name).unwrap(),
        Err(RemoveFailure::RegionInUse(_))
    ));
    assert!(matches!(
        control.forget(&base.layer).unwrap(),
        Err(ForgetFailure::LayerInUse(_))
    ));
    assert!(matches!(
        control.forget(&low.chain.own).unwrap(),
        Err(ForgetFailure::LayerInUse(_))
    ));
    let handed = mapping.memory.file().try_clone().unwrap();
    drop(mapping);
    assert!(
        matches!(
            control.remove(&low.name).unwrap(),
            Err(RemoveFailure::RegionInUse(_))
        ),
        "a copy of the descriptor still has the memory"
    );
    drop(handed);
    println!(
        "virtax-try: a region whose memory a descriptor still has is in use, and so is a layer a region has under it"
    );

    assert_eq!(control.remove(&low.name).unwrap(), Ok(low.name.clone()));
    assert!(matches!(
        control.holds(&low.chain.own).unwrap(),
        Err(NoSuchLayer { .. })
    ));
    let again = Memory::take(&name).unwrap().unwrap();
    assert_eq!(
        again.size(),
        Bytes(5 * PAGES * PAGE),
        "the memory stays while a region is in it"
    );
    let mapping = Mapping::of(again);
    assert_eq!(mapping.page(4 * PAGES + 1), stamped(1, 0x77));
    drop(mapping);
    assert_eq!(control.remove(&high.name).unwrap(), Ok(high.name.clone()));
    assert!(
        Memory::take(&name).unwrap().is_err(),
        "the memory goes with its last region"
    );
    assert!(matches!(
        control.remove(&high.name).unwrap(),
        Err(RemoveFailure::NoSuchRegion(_))
    ));
    println!(
        "virtax-try: removing a region takes its own layer with it, and the memory goes with its last region"
    );

    let unmapped = control
        .create(Bytes(PAGES * PAGE), std::slice::from_ref(&base.layer))
        .unwrap()
        .unwrap();
    assert_eq!(
        control.remove(&unmapped.name).unwrap(),
        Ok(unmapped.name.clone())
    );

    let storage = Storage::open().unwrap();
    let outgoing = storage.outgoing(&base.layer).unwrap().unwrap();
    assert_eq!(control.forget(&base.layer).unwrap(), Ok(base.layer.clone()));
    assert!(matches!(
        control.forget(&base.layer).unwrap(),
        Err(ForgetFailure::NoSuchLayer(_))
    ));
    let mut page = vec![0; PAGE as usize];
    outgoing.read(3 * PAGE, &mut page).unwrap();
    assert_eq!(
        page,
        base_page(3),
        "a layer being read out stays until it is closed"
    );
    drop(outgoing);
    std::fs::remove_file(&base.path).unwrap();
    println!(
        "virtax-try: a forgotten layer is gone by name, and lives on for whoever still reads it out"
    );
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn holds_lists_what_a_layer_has_of_its_own() {
    let run = std::process::id();
    let control = Control::open().unwrap();
    let path = try_directory().join(format!("virtax-sparse-{run}"));
    let file = File::create(&path).unwrap();
    for index in [0, 1, 2, 7, 20, 21] {
        std::os::unix::fs::FileExt::write_all_at(&file, &base_page(index), index * PAGE).unwrap();
    }
    file.set_len(32 * PAGE).unwrap();
    drop(file);
    let sparse = layer(&format!("sparse-{run}"));
    control
        .import(&sparse, &HostFile::from(path.clone()))
        .unwrap()
        .unwrap();
    let held = pages(&control.holds(&sparse).unwrap().unwrap());
    println!("virtax-try: a sparse file holds {held:?}");
    assert_eq!(held, vec![(0, 3), (7, 1), (20, 2)]);

    let (region, mapping) = mapped(
        &control,
        32,
        std::slice::from_ref(&sparse),
        &format!("sparse-{run}"),
    );
    assert_eq!(mapping.page(7), base_page(7));
    assert!(
        mapping.page(8).iter().all(|byte| *byte == 0),
        "a hole reads from below"
    );
    for index in [3, 4, 5, 9, 31] {
        mapping.write(index, 1);
    }
    assert_eq!(
        pages(&control.holds(&region.chain.own).unwrap().unwrap()),
        vec![(3, 3), (9, 1), (31, 1)]
    );
    assert!(matches!(
        control.holds(&layer(&format!("missing-{run}"))).unwrap(),
        Err(NoSuchLayer { .. })
    ));
    let many = control.create(Bytes(4096 * PAGE), &[]).unwrap().unwrap();
    let many_memory = format!("many-{run}");
    control
        .map(&many.name, &memory(&many_memory), Bytes(0))
        .unwrap()
        .unwrap();
    let scattered = Mapping::of(Memory::take(&memory(&many_memory)).unwrap().unwrap());
    for index in (0..4096).step_by(2) {
        scattered.write(index, 1);
    }
    assert_eq!(
        control.holds(&many.chain.own).unwrap().unwrap().len(),
        2048,
        "a long answer comes back whole"
    );
    removed(&control, vec![(region, mapping), (many, scattered)]);
    assert_eq!(control.forget(&sparse).unwrap(), Ok(sparse.clone()));
    std::fs::remove_file(&path).unwrap();
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn a_received_layer_comes_in_through_the_storage_device() {
    let run = std::process::id();
    let control = Control::open().unwrap();
    let storage = Storage::open().unwrap();
    let base = Base::imported(&control, "under", PAGES);
    let received = layer(&format!("received-{run}"));
    assert_eq!(
        control.receive(&received, Bytes(PAGES * PAGE)).unwrap(),
        Ok(received.clone())
    );
    assert!(
        control
            .receive(&received, Bytes(PAGES * PAGE))
            .unwrap()
            .is_err()
    );
    assert!(
        control
            .receive(&layer(&format!("odd-{run}")), Bytes(PAGE + 1))
            .is_err()
    );
    assert_eq!(
        control
            .create(Bytes(PAGES * PAGE), &[base.layer.clone(), received.clone()])
            .unwrap(),
        Err(CreateFailure::LayerIncomplete(LayerIncomplete {
            layer: received.clone()
        })),
        "a layer cannot go under a region before all of it is there"
    );
    assert!(storage.outgoing(&received).is_err(), "nor be read out");
    assert!(matches!(
        storage.incoming(&layer(&format!("missing-{run}"))).unwrap(),
        Err(NoSuchLayer { .. })
    ));
    assert!(
        storage.incoming(&base.layer).is_err(),
        "only a received layer is written in"
    );

    let incoming = storage.incoming(&received).unwrap().unwrap();
    assert_eq!(incoming.size(), PAGES * PAGE);
    assert!(storage.incoming(&received).is_err(), "one writer at a time");
    let written = [2u64, 3, 4, 10, 63];
    let mut run_of = Vec::new();
    for index in [2u64, 3, 4] {
        run_of.extend(stamped(index, 0xd0));
    }
    incoming.write(2 * PAGE, &run_of).unwrap();
    incoming.write(10 * PAGE, &stamped(10, 0xd0)).unwrap();
    incoming.write(63 * PAGE, &stamped(63, 0xd0)).unwrap();
    assert!(
        incoming.write(64 * PAGE, &base_page(0)).is_err(),
        "nothing past its size"
    );
    assert_eq!(
        pages(&control.holds(&received).unwrap().unwrap()),
        vec![(2, 3), (10, 1), (63, 1)]
    );
    incoming.finish().unwrap();
    assert!(
        storage.incoming(&received).is_err(),
        "a whole layer takes no more pages"
    );

    let (region, mapping) = mapped(
        &control,
        PAGES,
        &[base.layer.clone(), received.clone()],
        &format!("received-{run}"),
    );
    for index in 0..PAGES {
        let wanted = if written.contains(&index) {
            stamped(index, 0xd0)
        } else {
            base_page(index)
        };
        assert_eq!(mapping.page(index), wanted, "page {index}");
    }
    println!(
        "virtax-try: {received} came in through the storage device: its pages read from it, the rest from below"
    );
    assert!(matches!(
        control.forget(&received).unwrap(),
        Err(ForgetFailure::LayerInUse(_))
    ));
    removed(&control, vec![(region, mapping)]);
    assert_eq!(control.forget(&received).unwrap(), Ok(received.clone()));

    let abandoned = layer(&format!("abandoned-{run}"));
    control
        .receive(&abandoned, Bytes(PAGES * PAGE))
        .unwrap()
        .unwrap();
    let incoming = storage.incoming(&abandoned).unwrap().unwrap();
    incoming.write(0, &base_page(0)).unwrap();
    drop(incoming);
    let incoming = storage.incoming(&abandoned).unwrap().unwrap();
    incoming.write(PAGE, &base_page(1)).unwrap();
    assert_eq!(
        pages(&control.holds(&abandoned).unwrap().unwrap()),
        vec![(0, 2)],
        "a writer that went away can be followed by another"
    );
    assert_eq!(control.forget(&abandoned).unwrap(), Ok(abandoned.clone()));
    incoming.write(2 * PAGE, &base_page(2)).unwrap();
    drop(incoming);
    base.forgotten(&control);
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn a_layer_goes_out_through_the_storage_device_and_back_in() {
    let run = std::process::id();
    let control = Control::open().unwrap();
    let storage = Storage::open().unwrap();
    let base = Base::imported(&control, "out", PAGES);
    let (region, mapping) = mapped(
        &control,
        PAGES,
        std::slice::from_ref(&base.layer),
        &format!("out-{run}"),
    );
    for index in [0, 1, 5, 6, 7, 40] {
        mapping.write(index, 0xe0);
    }
    assert!(matches!(
        storage.outgoing(&region.chain.own).unwrap(),
        Err(OutgoingFailure::NotShared(_))
    ));
    assert!(matches!(
        storage.outgoing(&layer(&format!("missing-{run}"))).unwrap(),
        Err(OutgoingFailure::NoSuchLayer(_))
    ));
    let frozen = control.freeze(&region.name).unwrap().unwrap();
    let Some(Under::Shared(shared)) = frozen.chain.under.last().cloned() else {
        panic!("a frozen layer is shared")
    };
    mapping.write(5, 0xe1);
    let outgoing = storage.outgoing(&shared).unwrap().unwrap();
    let runs = outgoing.pages().unwrap();
    assert_eq!(runs, control.holds(&shared).unwrap().unwrap());
    assert_eq!(pages(&runs), vec![(0, 2), (5, 3), (40, 1)]);
    let out = read_out(&storage, &shared);
    for (index, page) in &out {
        assert_eq!(
            page,
            &stamped(*index, 0xe0),
            "page {index} as it was when frozen"
        );
    }
    let mut part = vec![0; 100];
    outgoing.read(6 * PAGE + 50, &mut part).unwrap();
    assert_eq!(part, stamped(6, 0xe0)[50..150]);
    let mut missing = vec![0; PAGE as usize];
    assert_eq!(
        outgoing
            .read(2 * PAGE, &mut missing)
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ENODATA)
    );
    let from_file = read_out(&storage, &base.layer);
    assert_eq!(from_file.len() as u64, PAGES);
    assert!(
        from_file
            .iter()
            .all(|(index, page)| page == &base_page(*index))
    );
    println!(
        "virtax-try: {shared} went out through the storage device: {} pages in {} runs, as they were when frozen",
        out.len(),
        runs.len()
    );

    let back = layer(&format!("back-{run}"));
    control
        .receive(&back, Bytes(PAGES * PAGE))
        .unwrap()
        .unwrap();
    let incoming = storage.incoming(&back).unwrap().unwrap();
    for (index, page) in &out {
        incoming.write(index * PAGE, page).unwrap();
    }
    incoming.finish().unwrap();
    let (again, restored) = mapped(
        &control,
        PAGES,
        &[base.layer.clone(), back.clone()],
        &format!("back-{run}"),
    );
    for index in 0..PAGES {
        let wanted = if [0, 1, 5, 6, 7, 40].contains(&index) {
            stamped(index, 0xe0)
        } else {
            base_page(index)
        };
        assert_eq!(restored.page(index), wanted, "page {index}");
    }
    println!("virtax-try: and came back in as {back}: a region over it reads what was frozen");
    drop(outgoing);
    removed(&control, vec![(region, mapping), (again, restored)]);
    for layer in [&back, &shared] {
        assert_eq!(control.forget(layer).unwrap(), Ok(layer.clone()));
    }
    base.forgotten(&control);
}

const HANDED: &str = "VIRTAX_TRY_HANDED";

fn send_descriptor(socket: &std::os::unix::net::UnixStream, descriptor: i32) {
    let mut byte = [0u8; 1];
    let mut vector = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    // SAFETY: CMSG_SPACE only computes a size.
    let space = unsafe { libc::CMSG_SPACE(size_of::<i32>() as u32) } as usize;
    let mut control = vec![0u8; space];
    // SAFETY: an all-zero msghdr is valid; its pointers are set below.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &raw mut vector;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = space;
    // SAFETY: the message has room for one header carrying one descriptor, and every pointer lives through the call.
    let sent = unsafe {
        let header = libc::CMSG_FIRSTHDR(&raw const message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(size_of::<i32>() as u32) as usize;
        libc::CMSG_DATA(header)
            .cast::<i32>()
            .write_unaligned(descriptor);
        libc::sendmsg(socket.as_raw_fd(), &raw const message, 0)
    };
    assert_eq!(sent, 1, "{}", std::io::Error::last_os_error());
}

fn receive_descriptor(socket: i32) -> i32 {
    let mut byte = [0u8; 1];
    let mut vector = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    // SAFETY: CMSG_SPACE only computes a size.
    let space = unsafe { libc::CMSG_SPACE(size_of::<i32>() as u32) } as usize;
    let mut control = vec![0u8; space];
    // SAFETY: an all-zero msghdr is valid; its pointers are set below.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &raw mut vector;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = space;
    // SAFETY: the message's buffers live through the call, and the header read is the one the kernel filled in.
    unsafe {
        assert_eq!(
            libc::recvmsg(socket, &raw mut message, 0),
            1,
            "{}",
            std::io::Error::last_os_error()
        );
        let header = libc::CMSG_FIRSTHDR(&raw const message);
        assert!(!header.is_null() && (*header).cmsg_type == libc::SCM_RIGHTS);
        libc::CMSG_DATA(header).cast::<i32>().read_unaligned()
    }
}

#[test]
#[ignore = "run by another_process_writes_to_memory_it_was_handed"]
fn handed_memory_is_written() {
    let Ok(handed) = std::env::var(HANDED) else {
        return;
    };
    let mut words = handed.split(',').map(|word| word.parse::<u64>().unwrap());
    let socket = i32::try_from(words.next().unwrap()).unwrap();
    let size = usize::try_from(words.next().unwrap()).unwrap();
    let descriptor = receive_descriptor(socket);
    // SAFETY: a shared mapping of the descriptor just received; it is unmapped below.
    let address = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            descriptor,
            0,
        )
    };
    assert_ne!(
        address,
        libc::MAP_FAILED,
        "{}",
        std::io::Error::last_os_error()
    );
    let memory = Shared(address.cast());
    for index in words {
        assert_eq!(
            memory.read(index),
            index as u8,
            "the other process reads the machine's page {index}"
        );
        memory.write(index, 0x42);
    }
    // SAFETY: the address and size are those mmap returned.
    unsafe { libc::munmap(address, size) };
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn another_process_writes_to_memory_it_was_handed() {
    let run = std::process::id();
    let control = Control::open().unwrap();
    let base = Base::imported(&control, "handed", PAGES);
    let (region, mapping) = mapped(
        &control,
        PAGES,
        std::slice::from_ref(&base.layer),
        &format!("handed-{run}"),
    );
    mapping.write(9, 0x10);
    assert_eq!(
        pages(&control.written(&region.name, region.size).unwrap().unwrap()),
        vec![(9, 1)]
    );
    for index in 0..PAGES {
        let _ = mapping.page(index)[0];
    }
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    // SAFETY: clearing close-on-exec on a descriptor this process owns, so that the child inherits it.
    let inherited = unsafe { libc::fcntl(theirs.as_raw_fd(), libc::F_SETFD, 0) };
    assert_eq!(inherited, 0);
    let written = [3u64, 4, 30];
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "handed_memory_is_written",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(
            HANDED,
            format!(
                "{},{},{}",
                theirs.as_raw_fd(),
                mapping.size,
                written.map(|index| index.to_string()).join(",")
            ),
        )
        .spawn()
        .unwrap();
    drop(theirs);
    send_descriptor(&ours, mapping.memory.file().as_raw_fd());
    let status = child.wait_with_output().unwrap().status;
    assert!(status.success(), "the other process: {status}");
    for index in 0..PAGES {
        let wanted = match index {
            3 | 4 | 30 => stamped(index, 0x42),
            9 => stamped(index, 0x10),
            _ => base_page(index),
        };
        assert_eq!(
            mapping.page(index),
            wanted,
            "page {index} as the vmm sees it"
        );
    }
    assert_eq!(
        pages(&control.written(&region.name, region.size).unwrap().unwrap()),
        vec![(3, 2), (30, 1)]
    );
    assert_eq!(
        pages(&control.holds(&region.chain.own).unwrap().unwrap()),
        vec![(3, 2), (9, 1), (30, 1)]
    );
    println!(
        "virtax-try: another process mapped the memory it was handed over a socket; its writes are in {} and counted as written",
        region.chain.own
    );
    removed(&control, vec![(region, mapping)]);
    base.forgotten(&control);
}

#[test]
#[ignore = "needs root and the host module loaded"]
fn freeze_holds_a_running_machine_briefly() {
    let run = std::process::id();
    let control = Control::open().unwrap();
    let storage = Storage::open().unwrap();
    let threads = threads();
    let sizes: Vec<u64> = std::env::var("VIRTAX_TRY_FREEZE_MIB")
        .ok()
        .filter(|sizes| !sizes.is_empty())
        .unwrap_or_else(|| "512".into())
        .split(',')
        .map(|mib| mib.parse().unwrap())
        .collect();
    for mib in sizes {
        let total = mib << 8;
        let (region, mapping) = mapped(&control, total, &[], &format!("brief-{mib}-{run}"));
        let written = |index: u64| index % 512 < 128 || index.is_multiple_of(97);
        striped(threads, &[&mapping], total, |memory, index| {
            if written(index) {
                memory.write(index, 0x5e);
            } else {
                let _ = memory.read(index);
            }
        });
        let started = std::time::Instant::now();
        let frozen = control.freeze(&region.name).unwrap().unwrap();
        let first = started.elapsed();
        let Some(Under::Shared(shared)) = frozen.chain.under.last().cloned() else {
            panic!("a frozen layer is shared")
        };
        let held = control.holds(&shared).unwrap().unwrap();
        striped(threads, &[&mapping], total, |memory, index| {
            if index.is_multiple_of(4096) {
                memory.write(index, 0x6f);
            }
        });
        let started = std::time::Instant::now();
        let again = control.freeze(&region.name).unwrap().unwrap();
        let second = started.elapsed();
        println!(
            "virtax-try: freeze of {mib} MiB with every page mapped and {} MiB written took {:.2} ms; frozen again after {} more pages were written, {:.2} ms",
            held.iter().map(|run| run.size.0).sum::<u64>() >> 20,
            first.as_secs_f64() * 1000.0,
            total / 4096,
            second.as_secs_f64() * 1000.0
        );
        for index in [0, 1, 200, 511, 97 * 3, 4096 + 1] {
            mapping.write(index, 0x7a);
        }
        assert_eq!(
            pages(&control.holds(&again.chain.own).unwrap().unwrap()),
            vec![(0, 2), (200, 1), (97 * 3, 1), (511, 1), (4096 + 1, 1)],
            "after a freeze the next write to any page copies into the new own layer"
        );
        assert_eq!(control.holds(&shared).unwrap().unwrap(), held);
        let outgoing = storage.outgoing(&shared).unwrap().unwrap();
        let mut page = vec![0; PAGE as usize];
        outgoing.read(PAGE, &mut page).unwrap();
        assert_eq!(
            page[100], 0x5e,
            "the frozen layer keeps what was written before the freeze"
        );
        drop(outgoing);
        let Some(Under::Shared(second_shared)) = again.chain.under.last().cloned() else {
            panic!("a frozen layer is shared")
        };
        removed(&control, vec![(again, mapping)]);
        for layer in [&second_shared, &shared] {
            assert_eq!(control.forget(layer).unwrap(), Ok(layer.clone()));
        }
    }
}
