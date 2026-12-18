use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use virtax_host_module::{
    Control, Memory, MemoryLayerName, MemoryName, PAGE, Pages, Region, RegionName, Storage, Under,
};
use virtax_machine::{Bytes, HostFile};

use crate::mapping::{Address, Mapping};

pub(crate) const PAGES: u64 = 64;

/// Every layer name the tests have made, in order, so that a test that fails
/// can forget those it made (see [`Opened`]).
static NAMED: Mutex<Vec<MemoryLayerName>> = Mutex::new(Vec::new());

pub(crate) fn layer(name: &str) -> MemoryLayerName {
    let layer = MemoryLayerName::try_from(name).expect("the test machine can do this");
    NAMED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(layer.clone());
    layer
}

/// The module's control as a test opens it. A test that fails takes out of
/// the module, as it unwinds, what it made there: every region made since it
/// opened the control, every layer named since, and the put-away it ordered.
/// Without that, a failed test leaves pages put away, the module refuses the
/// next test's put-away file while they are (EBUSY), and one failure takes the
/// tests after it with it. A test that passes is left to remove what it made,
/// as each does, and removal::nothing_is_left_once_everything_is_removed
/// checks that it did.
pub(crate) struct Opened {
    control: Control,
    regions: Vec<RegionName>,
    named: usize,
}

pub(crate) fn open() -> std::io::Result<Opened> {
    let control = Control::open()?;
    let regions = control
        .regions()?
        .unwrap_or_default()
        .into_iter()
        .map(|listed| listed.region)
        .collect();
    let named = NAMED.lock().unwrap_or_else(PoisonError::into_inner).len();
    Ok(Opened {
        control,
        regions,
        named,
    })
}

impl std::ops::Deref for Opened {
    type Target = Control;

    fn deref(&self) -> &Control {
        &self.control
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let made: Vec<RegionName> = self
            .control
            .regions()
            .ok()
            .flatten()
            .unwrap_or_default()
            .into_iter()
            .map(|listed| listed.region)
            .filter(|region| !self.regions.contains(region))
            .collect();
        let removed = made
            .iter()
            .filter(|region| matches!(self.control.remove(region), Ok(Ok(_))))
            .count();
        let named: Vec<MemoryLayerName> =
            NAMED.lock().unwrap_or_else(PoisonError::into_inner)[self.named..].to_vec();
        // Forgotten again until no more go: a layer goes only once none lies over it.
        let mut forgotten = 0;
        loop {
            let gone = named
                .iter()
                .filter(|layer| matches!(self.control.forget(layer), Ok(Ok(_))))
                .count();
            if gone == 0 {
                break;
            }
            forgotten += gone;
        }
        let off = self.control.put_away(None, None).is_ok();
        eprintln!(
            "virtax-try: the test failed: of what it made, {removed} of {} regions removed and {forgotten} layers forgotten, the put-away {}",
            made.len(),
            if off { "off" } else { "not turned off" }
        );
    }
}

pub(crate) fn own() -> MemoryLayerName {
    static MADE: AtomicU64 = AtomicU64::new(0);
    let made = MADE.fetch_add(1, Ordering::Relaxed);
    layer(&format!("own-{}-{made}", std::process::id()))
}

pub(crate) fn memory(name: &str) -> MemoryName {
    MemoryName::try_from(name).expect("the test machine can do this")
}

pub(crate) fn base_page(index: u64) -> Vec<u8> {
    let mut page = vec![index as u8 ^ 0x5a; PAGE as usize];
    page[..8].copy_from_slice(&index.to_le_bytes());
    page
}

pub(crate) fn stamped(index: u64, byte: u8) -> Vec<u8> {
    let mut page = base_page(index);
    page[100] = byte;
    page
}

pub(crate) fn pages(runs: &[Pages]) -> Vec<(u64, u64)> {
    runs.iter()
        .map(|run| (run.from.0 / PAGE, run.size.0 / PAGE))
        .collect()
}

pub(crate) struct Base {
    pub(crate) path: PathBuf,
    pub(crate) layer: MemoryLayerName,
}

impl Base {
    pub(crate) fn imported(control: &Control, label: &str, pages: u64) -> Self {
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

    pub(crate) fn forgotten(self, control: &Control) {
        forgotten(control, [&self.layer]);
        std::fs::remove_file(&self.path).expect("the test machine can do this");
    }
}

pub(crate) fn mapped(
    control: &Control,
    size: u64,
    over: &[MemoryLayerName],
    name: &str,
) -> (Region, Mapping) {
    let region = control
        .create(Bytes(size * PAGE), over, &own())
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

pub(crate) fn removed(control: &Control, made: Vec<(Region, Mapping)>) {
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

pub(crate) fn forgotten<'a>(
    control: &Control,
    layers: impl IntoIterator<Item = &'a MemoryLayerName>,
) {
    for layer in layers {
        assert_eq!(
            control.forget(layer).expect("the test machine can do this"),
            Ok(layer.clone())
        );
    }
}

pub(crate) fn freeze(control: &Control, region: &Region) -> Region {
    let own = own();
    let frozen = control
        .freeze(&region.name, &own)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    assert_eq!(frozen.chain.own, own);
    frozen
}

pub(crate) fn frozen_layer(region: &Region) -> MemoryLayerName {
    let Some(Under::Shared(frozen)) = region.chain.under.last() else {
        panic!("a frozen layer is shared")
    };
    frozen.clone()
}

pub(crate) fn read_out(storage: &Storage, layer: &MemoryLayerName) -> Vec<(u64, Vec<u8>)> {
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

pub(crate) fn threads() -> usize {
    std::env::var("VIRTAX_TRY_THREADS")
        .ok()
        .and_then(|threads| threads.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, std::num::NonZero::get))
}

pub(crate) fn try_directory() -> PathBuf {
    PathBuf::from(std::env::var("VIRTAX_TRY_DIR").unwrap_or_else(|_| "/tmp".into()))
}

pub(crate) fn away_directory() -> PathBuf {
    std::env::var_os("VIRTAX_TRY_AWAY_DIR").map_or_else(try_directory, PathBuf::from)
}

pub(crate) fn quiet() -> bool {
    std::env::var_os("VIRTAX_TRY_QUIET").is_some()
}

pub(crate) fn free_memory() -> u64 {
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

pub(crate) fn timed(what: &str, pages: u64, work: impl FnOnce()) {
    let started = std::time::Instant::now();
    work();
    let took = started.elapsed();
    println!(
        "virtax-try: {what}: {pages} faults in {:.1} ms, {:.0} faults/s",
        took.as_secs_f64() * 1000.0,
        pages as f64 / took.as_secs_f64()
    );
}

pub(crate) fn striped(
    threads: usize,
    mappings: &[&Mapping],
    pages: u64,
    each: impl Fn(&Address, u64) + Sync,
) {
    let addresses: Vec<Address> = mappings.iter().map(|mapping| mapping.address()).collect();
    std::thread::scope(|scope| {
        for thread in 0..threads {
            let memory = &addresses[thread % addresses.len()];
            let per_memory = threads.div_ceil(addresses.len()).max(1) as u64;
            let stripe = (thread / addresses.len()) as u64;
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

/// A cgroup in which the threads moved into it run `quota` microseconds of
/// each `period` between them, so that a walk the kernel does for one goes
/// on that much longer: what other threads do then is placed inside it.
pub(crate) struct Slowing {
    group: PathBuf,
}

const CGROUP: &str = "/sys/fs/cgroup";

fn written_to(path: &Path, what: &str) {
    std::fs::write(path, what)
        .unwrap_or_else(|error| panic!("{}: {what}: {error}", path.display()));
}

pub(crate) fn tid() -> i32 {
    // SAFETY: gettid takes nothing and cannot fail.
    unsafe { libc::gettid() }
}

impl Slowing {
    pub(crate) fn made(quota: u32, period: u32) -> Self {
        let root = Path::new(CGROUP);
        if !root.join("cgroup.controllers").exists() {
            let (source, target, kind) = (c"none", c"/sys/fs/cgroup", c"cgroup2");
            // SAFETY: the strings are NUL-terminated and live through the call.
            let mounted = unsafe {
                libc::mount(
                    source.as_ptr(),
                    target.as_ptr(),
                    kind.as_ptr(),
                    0,
                    std::ptr::null(),
                )
            };
            assert_eq!(
                mounted,
                0,
                "cgroup2 mounts: {}",
                std::io::Error::last_os_error()
            );
        }
        let group = root.join(format!("virtax-try-{}", std::process::id()));
        std::fs::create_dir(&group).expect("the test machine can do this");
        std::fs::create_dir(group.join("slow")).expect("the test machine can do this");
        written_to(&group.join("slow/cgroup.type"), "threaded");
        written_to(&root.join("cgroup.subtree_control"), "+cpu");
        written_to(&group.join("cgroup.subtree_control"), "+cpu");
        written_to(&group.join("cgroup.procs"), &std::process::id().to_string());
        written_to(&group.join("slow/cpu.max"), &format!("{quota} {period}"));
        Self { group }
    }

    pub(crate) fn slow(&self, thread: i32) {
        written_to(&self.group.join("slow/cgroup.threads"), &thread.to_string());
    }

    pub(crate) fn release(&self) {
        written_to(&self.group.join("slow/cpu.max"), "max 100000");
    }
}

impl Drop for Slowing {
    fn drop(&mut self) {
        self.release();
        let _ = std::fs::write(
            Path::new(CGROUP).join("cgroup.procs"),
            std::process::id().to_string(),
        );
        let _ = std::fs::remove_dir(self.group.join("slow"));
        let _ = std::fs::remove_dir(&self.group);
    }
}
