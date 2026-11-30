use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use virtax_machine::Bytes;
use virtax_storage::engine::{
    AnyLayer, Asking, Chain, Cluster, Disk, DiskError, Engine, EngineConfig, EngineError, FilePool,
    LayerName, MemoryLayerName, NoSuchLayer, NoSuchVolume, NodeName, PageSink, PageSource, Pages,
    PoolFull, PoolIo, PoolName, Segment, Told, Use, Volume, VolumeName,
};

const MIB: u64 = 1 << 20;

struct State {
    volumes: HashMap<VolumeName, Volume>,
    segments: Vec<Segment>,
    told: Vec<(NodeName, Told)>,
}

#[derive(Clone)]
struct Record {
    state: Arc<Mutex<State>>,
}

impl Record {
    fn new(pool: &str, size: u64, segment: u64) -> Self {
        let segments = (0..size / segment)
            .map(|index| Segment {
                on: PoolName::from(pool),
                at: index * segment,
                usage: Use::Free,
            })
            .collect();
        Self {
            state: Arc::new(Mutex::new(State {
                volumes: HashMap::new(),
                segments,
                told: Vec::new(),
            })),
        }
    }

    fn view(&self, node: &str) -> Arc<View> {
        Arc::new(View {
            node: NodeName::from(node),
            record: self.clone(),
        })
    }

    fn put(&self, name: &str, size: u64, frozen: &[&str], live: Option<&str>, open: Option<&str>) {
        let volume = Volume {
            name: VolumeName::from(name),
            size,
            chain: Chain {
                frozen: frozen.iter().map(|layer| LayerName::from(*layer)).collect(),
                live: live.map(LayerName::from),
            },
            open: open.map(NodeName::from),
        };
        self.state
            .lock()
            .expect("record")
            .volumes
            .insert(volume.name.clone(), volume);
    }

    fn told(&self) -> Vec<Told> {
        let state = self.state.lock().expect("record");
        state.told.iter().map(|(_, told)| told.clone()).collect()
    }

    fn whole(&self, layer: &AnyLayer) -> bool {
        self.told().contains(&Told::Whole(layer.clone()))
    }

    fn sealed(&self, layer: &AnyLayer) -> usize {
        let state = self.state.lock().expect("record");
        state
            .segments
            .iter()
            .filter(
                |segment| matches!(&segment.usage, Use::Sealed { layer: held } if held == layer),
            )
            .count()
    }
}

struct View {
    node: NodeName,
    record: Record,
}

impl Cluster for View {
    fn volume(&self, volume: &VolumeName) -> Result<(Volume, Vec<Segment>), Asking<NoSuchVolume>> {
        let state = self.record.state.lock().expect("record");
        let found = state
            .volumes
            .get(volume)
            .cloned()
            .ok_or(Asking::No(NoSuchVolume {
                volume: volume.clone(),
            }))?;
        let segments = state
            .segments
            .iter()
            .filter(|segment| segment.usage != Use::Free)
            .cloned()
            .collect();
        Ok((found, segments))
    }

    fn segment(&self, layer: AnyLayer) -> Result<Segment, Asking<PoolFull>> {
        let mut state = self.record.state.lock().expect("record");
        let free = state
            .segments
            .iter_mut()
            .find(|segment| segment.usage == Use::Free)
            .ok_or(Asking::No(PoolFull))?;
        free.usage = Use::Held {
            by: self.node.clone(),
            layer,
        };
        Ok(free.clone())
    }

    fn layer(&self, layer: &MemoryLayerName) -> Result<Vec<Segment>, Asking<NoSuchLayer>> {
        let state = self.record.state.lock().expect("record");
        let wanted = AnyLayer::Memory(layer.clone());
        let segments: Vec<Segment> = state
            .segments
            .iter()
            .filter(|segment| segment.layer() == Some(&wanted))
            .cloned()
            .collect();
        if segments.is_empty() {
            return Err(Asking::No(NoSuchLayer {
                layer: layer.clone(),
            }));
        }
        Ok(segments)
    }

    fn tell(&self, told: Told) {
        let mut state = self.record.state.lock().expect("record");
        if let Told::Whole(layer) = &told {
            for segment in &mut state.segments {
                if segment.layer() == Some(layer) {
                    segment.usage = Use::Sealed {
                        layer: layer.clone(),
                    };
                }
            }
        }
        state.told.push((self.node.clone(), told));
    }
}

struct Place {
    dir: tempfile::TempDir,
    pool: Arc<FilePool>,
    record: Record,
    segment: u64,
    chunk: u64,
}

impl Place {
    fn new(pool_size: u64, segment: u64, chunk: u64) -> Self {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let pool = Arc::new(
            FilePool::create(&dir.path().join("pool"), pool_size, 512).expect("a file pool"),
        );
        Self {
            record: Record::new("pool-a", pool_size, segment),
            dir,
            pool,
            segment,
            chunk,
        }
    }

    fn small() -> Self {
        Self::new(512 * MIB, 4 * MIB, 2 * MIB)
    }

    fn worker(&self, node: &str) -> Arc<Engine> {
        let pools: HashMap<PoolName, Arc<dyn PoolIo>> = HashMap::from([(
            PoolName::from("pool-a"),
            Arc::clone(&self.pool) as Arc<dyn PoolIo>,
        )]);
        Engine::new(EngineConfig {
            node: NodeName::from(node),
            local: self.dir.path().join(node),
            pools,
            chunk: self.chunk,
            segment: self.segment,
            cluster: self.record.view(node),
        })
        .expect("an engine")
    }
}

struct Model {
    bytes: Vec<u8>,
}

impl Model {
    fn new(size: u64) -> Self {
        Self {
            bytes: vec![0; size as usize],
        }
    }

    fn write(&mut self, disk: &Disk, at: u64, data: &[u8]) {
        disk.write(at, data).expect("a write");
        self.bytes[at as usize..at as usize + data.len()].copy_from_slice(data);
    }

    fn zero(&mut self, disk: &Disk, at: u64, len: u64) {
        disk.write_zeroes(at, len).expect("write zeroes");
        self.bytes[at as usize..(at + len) as usize].fill(0);
    }

    fn check(&self, disk: &Disk) {
        let mut seed = 99;
        let size = self.bytes.len() as u64;
        let mut whole = vec![0; size as usize];
        disk.read(0, &mut whole).expect("a read of the whole disk");
        assert!(whole == self.bytes, "the whole disk differs from the model");
        for _ in 0..200 {
            seed = next(seed);
            let at = (seed >> 11) % (size / 512) * 512;
            let len = ((seed >> 40) % 64 + 1) * 512;
            let len = len.min(size - at);
            let mut read = vec![0; len as usize];
            disk.read(at, &mut read).expect("a read");
            assert!(
                read[..] == self.bytes[at as usize..(at + len) as usize],
                "{len} bytes at {at} differ"
            );
        }
    }
}

fn next(seed: u64) -> u64 {
    seed.wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407)
}

fn pattern(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|_| {
            state = next(state);
            (state >> 56) as u8
        })
        .collect()
}

fn scribble(model: &mut Model, disk: &Disk, seed: u64, writes: usize) {
    let size = model.bytes.len() as u64;
    let mut state = seed;
    for index in 0..writes {
        state = next(state);
        let sectors = match index % 4 {
            0 => 1,
            1 => 8,
            2 => 8 * ((state >> 50) % 64 + 1),
            _ => (state >> 30) % 4000 + 1,
        };
        let len = (sectors * 512).min(size);
        let at = (state >> 9) % ((size - len) / 512 + 1) * 512;
        if index % 17 == 16 {
            model.zero(disk, at, len);
        } else {
            model.write(disk, at, &pattern(state, len as usize));
        }
    }
}

fn settle(engine: &Engine) {
    assert!(
        engine.settle(Duration::from_secs(60)),
        "the engine did not settle"
    );
}

#[test]
fn writes_read_back_from_the_live_layer() {
    let place = Place::small();
    place.record.put("v", 64 * MIB, &[], Some("v-0"), None);
    let engine = place.worker("worker-0");
    let disk = engine.warm(&VolumeName::from("v")).expect("warm");
    assert!(Arc::ptr_eq(
        &disk,
        &engine.warm(&VolumeName::from("v")).expect("warm again")
    ));
    let mut model = Model::new(64 * MIB);
    scribble(&mut model, &disk, 1, 600);
    model.check(&disk);
    disk.flush().expect("a flush");
    settle(&engine);
    let told = place.record.told();
    assert!(told.iter().any(|told| matches!(told, Told::Pushed { .. })));
    let mut buffer = [0; 100];
    assert!(matches!(
        disk.read(1, &mut buffer),
        Err(DiskError::Unaligned { .. })
    ));
    let mut buffer = [0; 1024];
    assert!(matches!(
        disk.read(64 * MIB - 512, &mut buffer),
        Err(DiskError::OutOfRange { .. })
    ));
}

#[test]
fn a_chain_four_deep_reads_the_same_on_another_worker() {
    let place = Place::small();
    let size = 48 * MIB;
    place
        .record
        .put("v", size, &[], Some("v-0"), Some("worker-0"));
    let first = place.worker("worker-0");
    let disk = first.warm(&VolumeName::from("v")).expect("warm");
    let mut model = Model::new(size);
    let mut layers = Vec::new();
    for round in 0..4u64 {
        scribble(&mut model, &disk, 100 + round, 300);
        model.write(
            &disk,
            round * 7 * MIB + 3 * 512,
            &pattern(round, (5 * MIB) as usize),
        );
        let next = format!("v-{}", round + 1);
        first
            .freeze(&VolumeName::from("v"), LayerName::from(next.as_str()))
            .expect("freeze");
        layers.push(format!("v-{round}"));
        model.check(&disk);
    }
    settle(&first);
    for layer in &layers {
        assert!(
            place
                .record
                .whole(&AnyLayer::Disk(LayerName::from(layer.as_str())))
        );
        assert!(
            place
                .record
                .sealed(&AnyLayer::Disk(LayerName::from(layer.as_str())))
                >= 2
        );
    }
    let frozen: Vec<&str> = layers.iter().map(String::as_str).collect();
    place
        .record
        .put("copy", size, &frozen, Some("copy-0"), Some("worker-1"));
    let second = place.worker("worker-1");
    let copy = second
        .warm(&VolumeName::from("copy"))
        .expect("warm the copy");
    let read_before = place.pool.read_bytes();
    model.check(&copy);
    assert!(
        place.pool.read_bytes() > read_before,
        "the copy read nothing from the pool"
    );
    let read_once = place.pool.read_bytes();
    model.check(&copy);
    assert_eq!(
        place.pool.read_bytes(),
        read_once,
        "kept chunks were read from the pool again"
    );
    let mut copy_model = Model {
        bytes: model.bytes.clone(),
    };
    scribble(&mut copy_model, &copy, 555, 200);
    copy_model.check(&copy);
    model.check(&disk);
    place
        .record
        .put("same", size, &frozen, Some("same-0"), None);
    let same = second
        .warm(&VolumeName::from("same"))
        .expect("warm a second copy");
    let read_twice = place.pool.read_bytes();
    model.check(&same);
    assert_eq!(
        place.pool.read_bytes(),
        read_twice,
        "a second volume did not share kept chunks"
    );
}

#[test]
fn a_freeze_while_writing_splits_the_writes_at_the_order() {
    let place = Place::small();
    let blocks = 2048u64;
    let size = blocks * 4096;
    place.record.put("v", size, &[], Some("v-0"), None);
    let engine = place.worker("worker-0");
    let disk = engine.warm(&VolumeName::from("v")).expect("warm");
    let started = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let threads = 4u64;
    let mut handles = Vec::new();
    for thread_index in 0..threads {
        let disk = Arc::clone(&disk);
        let (started, done, stop) = (Arc::clone(&started), Arc::clone(&done), Arc::clone(&stop));
        handles.push(thread::spawn(move || {
            let mut log = Vec::new();
            let mut stamp = 0u64;
            while !stop.load(Ordering::SeqCst) {
                let block = thread_index + (stamp % (blocks / threads)) * threads;
                let after_done = done.load(Ordering::SeqCst);
                let mut data = vec![0u8; 4096];
                data[..8].copy_from_slice(&(stamp + 1).to_le_bytes());
                data[8..16].copy_from_slice(&block.to_le_bytes());
                disk.write(block * 4096, &data).expect("a write");
                let before_start = !started.load(Ordering::SeqCst);
                log.push((block, stamp, before_start, after_done));
                stamp += 1;
            }
            log
        }));
    }
    thread::sleep(Duration::from_millis(150));
    started.store(true, Ordering::SeqCst);
    let begun = Instant::now();
    engine
        .freeze(&VolumeName::from("v"), LayerName::from("v-1"))
        .expect("freeze");
    let took = begun.elapsed();
    done.store(true, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(150));
    stop.store(true, Ordering::SeqCst);
    let logs: Vec<_> = handles
        .into_iter()
        .flat_map(|handle| handle.join().expect("a writer"))
        .collect();
    assert!(
        took < Duration::from_millis(100),
        "the freeze took {took:?}"
    );
    settle(&engine);
    place.record.put("frozen", size, &["v-0"], None, None);
    let other = place.worker("worker-1");
    let frozen = other
        .warm(&VolumeName::from("frozen"))
        .expect("warm the frozen volume");
    assert!(matches!(
        frozen.write(0, &[0; 512]),
        Err(DiskError::ReadOnly(_))
    ));
    let mut seen_before = 0;
    let mut seen_after = 0;
    for block in 0..blocks {
        let mine: Vec<_> = logs.iter().filter(|entry| entry.0 == block).collect();
        let floor = mine
            .iter()
            .filter(|entry| entry.2)
            .map(|entry| entry.1)
            .max();
        let ceiling = mine
            .iter()
            .filter(|entry| entry.3)
            .map(|entry| entry.1)
            .min();
        let mut data = vec![0; 4096];
        frozen.read(block * 4096, &mut data).expect("a read");
        let stamp = u64::from_le_bytes(data[..8].try_into().expect("8 bytes")).wrapping_sub(1);
        if data.iter().all(|byte| *byte == 0) {
            assert!(
                floor.is_none(),
                "block {block} lost a write made before the freeze"
            );
            continue;
        }
        assert_eq!(
            u64::from_le_bytes(data[8..16].try_into().expect("8 bytes")),
            block
        );
        if let Some(floor) = floor {
            assert!(
                stamp >= floor,
                "block {block}: {stamp} is older than {floor}"
            );
            seen_before += 1;
        }
        if let Some(ceiling) = ceiling {
            assert!(
                stamp < ceiling,
                "block {block}: {stamp} was written after the freeze"
            );
            seen_after += 1;
        }
    }
    assert!(seen_before > 0 && seen_after > 0);
    assert!(place.record.told().contains(&Told::Frozen {
        volume: VolumeName::from("v"),
        live: LayerName::from("v-1"),
    }));
}

#[test]
fn readers_of_one_chunk_share_one_fetch_and_the_first_bytes_come_first() {
    let place = Place::new(512 * MIB, 64 * MIB, 16 * MIB);
    let size = 64 * MIB;
    place.record.put("v", size, &[], Some("v-0"), None);
    let writer = place.worker("worker-0");
    let disk = writer.warm(&VolumeName::from("v")).expect("warm");
    let mut model = Model::new(size);
    model.write(&disk, 0, &pattern(5, (40 * MIB) as usize));
    writer
        .freeze(&VolumeName::from("v"), LayerName::from("v-1"))
        .expect("freeze");
    settle(&writer);
    place
        .record
        .put("copy", size, &["v-0"], Some("copy-0"), None);
    let reader = place.worker("worker-1");
    let copy = reader.warm(&VolumeName::from("copy")).expect("warm");
    place.pool.set_delay(Duration::from_millis(25));
    let before = place.pool.commands();
    let mut readers = Vec::new();
    for index in 0..12u64 {
        let copy = Arc::clone(&copy);
        let expected = model.bytes[(index * 1_300_000 / 4096 * 4096) as usize..][..4096].to_vec();
        readers.push(thread::spawn(move || {
            let at = index * 1_300_000 / 4096 * 4096;
            let mut data = vec![0; 4096];
            copy.read(at, &mut data).expect("a read");
            assert!(data == expected, "4 KiB at {at} differ");
        }));
    }
    for reader in readers {
        reader.join().expect("a reader");
    }
    assert_eq!(
        place.pool.commands() - before,
        16,
        "one chunk is 16 commands of 1 MiB"
    );
    let first = Instant::now();
    let mut data = vec![0; 4096];
    copy.read(16 * MIB + 9 * MIB, &mut data).expect("a read");
    let first = first.elapsed();
    let whole = Instant::now();
    let mut chunk = vec![0; (16 * MIB) as usize];
    copy.read(32 * MIB, &mut chunk).expect("a whole chunk");
    let whole = whole.elapsed();
    place.pool.set_delay(Duration::ZERO);
    assert!(chunk[..] == model.bytes[(32 * MIB) as usize..(48 * MIB) as usize]);
    assert!(
        first < whole,
        "the first 4 KiB took {first:?}, a whole chunk {whole:?}"
    );
    model.check(&copy);
}

#[test]
fn a_live_log_comes_back_after_the_storage_server_stops() {
    let place = Place::small();
    let size = 32 * MIB;
    place
        .record
        .put("v", size, &[], Some("v-0"), Some("worker-0"));
    let mut model = Model::new(size);
    {
        let engine = place.worker("worker-0");
        let disk = engine.warm(&VolumeName::from("v")).expect("warm");
        scribble(&mut model, &disk, 7, 300);
        disk.flush().expect("a flush");
        settle(&engine);
        place.pool.set_delay(Duration::from_millis(200));
        scribble(&mut model, &disk, 8, 300);
        disk.flush().expect("a flush");
        engine.stop();
        place.pool.set_delay(Duration::ZERO);
    }
    let local = place.dir.path().join("worker-0/layers/v-0");
    let last = std::fs::read_dir(&local)
        .expect("the layer's files")
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .max()
        .expect("a log file");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(local.join(last.to_string()))
        .expect("the last log file");
    let torn = pattern(1, 4096);
    use std::os::unix::fs::FileExt;
    let mut probe = vec![0; 4096];
    let mut at = 4096;
    while at + 4096 <= place.segment {
        std::fs::File::open(local.join(last.to_string()))
            .expect("the log")
            .read_exact_at(&mut probe, at)
            .expect("a probe");
        if probe.iter().all(|byte| *byte == 0) {
            break;
        }
        at += 4096;
    }
    file.write_all_at(&torn, at).expect("a torn tail");
    let engine = place.worker("worker-0");
    let disk = engine
        .warm(&VolumeName::from("v"))
        .expect("warm after a restart");
    model.check(&disk);
    scribble(&mut model, &disk, 9, 200);
    model.check(&disk);
    engine
        .freeze(&VolumeName::from("v"), LayerName::from("v-1"))
        .expect("freeze");
    settle(&engine);
    place
        .record
        .put("copy", size, &["v-0"], Some("copy-0"), None);
    let other = place.worker("worker-1");
    model.check(
        &other
            .warm(&VolumeName::from("copy"))
            .expect("warm the copy"),
    );
}

#[test]
fn a_frozen_layer_left_unfinished_is_finished_after_a_restart() {
    let place = Place::small();
    let size = 32 * MIB;
    place
        .record
        .put("v", size, &[], Some("v-0"), Some("worker-0"));
    let mut model = Model::new(size);
    {
        let engine = place.worker("worker-0");
        let disk = engine.warm(&VolumeName::from("v")).expect("warm");
        scribble(&mut model, &disk, 21, 400);
        place.pool.set_broken(true);
        scribble(&mut model, &disk, 22, 100);
        engine
            .freeze(&VolumeName::from("v"), LayerName::from("v-1"))
            .expect("freeze");
        thread::sleep(Duration::from_millis(100));
        engine.stop();
        place.pool.set_broken(false);
    }
    assert!(!place.record.whole(&AnyLayer::Disk(LayerName::from("v-0"))));
    place
        .record
        .put("copy", size, &["v-0"], Some("copy-0"), Some("worker-1"));
    let other = place.worker("worker-1");
    assert!(matches!(
        other.warm(&VolumeName::from("copy")),
        Err(EngineError::NotWhole(_))
    ));
    place
        .record
        .put("v", size, &["v-0"], Some("v-1"), Some("worker-0"));
    let engine = place.worker("worker-0");
    let disk = engine
        .warm(&VolumeName::from("v"))
        .expect("warm after a restart");
    model.check(&disk);
    settle(&engine);
    assert!(
        place.record.whole(&AnyLayer::Disk(LayerName::from("v-0"))),
        "{:?}",
        place.record.told()
    );
    place
        .record
        .put("copy-2", size, &["v-0"], Some("copy-2-0"), Some("worker-1"));
    model.check(
        &other
            .warm(&VolumeName::from("copy-2"))
            .expect("warm the copy"),
    );
}

#[test]
fn a_live_layer_opens_on_another_worker_from_the_pool() {
    let place = Place::small();
    let size = 32 * MIB;
    place
        .record
        .put("v", size, &[], Some("v-0"), Some("worker-0"));
    let mut model = Model::new(size);
    {
        let engine = place.worker("worker-0");
        let disk = engine.warm(&VolumeName::from("v")).expect("warm");
        scribble(&mut model, &disk, 31, 500);
        disk.flush().expect("a flush");
        settle(&engine);
    }
    let elsewhere = place.worker("worker-2");
    assert!(matches!(
        elsewhere.warm(&VolumeName::from("v")),
        Err(EngineError::OpenElsewhere { .. })
    ));
    drop(elsewhere);
    place
        .record
        .put("v", size, &[], Some("v-0"), Some("worker-1"));
    let other = place.worker("worker-1");
    let disk = other
        .warm(&VolumeName::from("v"))
        .expect("warm on another worker");
    model.check(&disk);
    scribble(&mut model, &disk, 32, 300);
    model.check(&disk);
    other
        .freeze(&VolumeName::from("v"), LayerName::from("v-1"))
        .expect("freeze");
    settle(&other);
    place
        .record
        .put("copy", size, &["v-0"], Some("copy-0"), None);
    let third = place.worker("worker-3");
    model.check(
        &third
            .warm(&VolumeName::from("copy"))
            .expect("warm the copy"),
    );
}

struct Source {
    pages: Vec<Pages>,
    memory: Vec<u8>,
    fail_after: Option<u64>,
    reads: AtomicU64,
}

impl PageSource for Source {
    fn pages(&self) -> Vec<Pages> {
        self.pages.clone()
    }

    fn read(&self, from: u64, into: &mut [u8]) -> std::io::Result<()> {
        let count = self.reads.fetch_add(into.len() as u64, Ordering::SeqCst);
        if self.fail_after.is_some_and(|limit| count >= limit) {
            return Err(std::io::Error::other("the module went away"));
        }
        into.copy_from_slice(&self.memory[from as usize..from as usize + into.len()]);
        Ok(())
    }
}

struct Sink {
    memory: Mutex<Vec<u8>>,
    written: Mutex<Vec<(u64, u64)>>,
    finished: AtomicBool,
}

impl PageSink for Sink {
    fn write(&self, from: u64, data: &[u8]) -> std::io::Result<()> {
        self.memory.lock().expect("sink")[from as usize..from as usize + data.len()]
            .copy_from_slice(data);
        self.written
            .lock()
            .expect("sink")
            .push((from, data.len() as u64));
        Ok(())
    }

    fn finish(&self) -> std::io::Result<()> {
        self.finished.store(true, Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn a_layer_of_memory_goes_into_the_pool_and_comes_back_whole() {
    let place = Place::small();
    let size = 160 * MIB;
    let memory = pattern(77, size as usize);
    let pages = vec![
        Pages {
            from: Bytes(0),
            size: Bytes(4096),
        },
        Pages {
            from: Bytes(3 * 4096),
            size: Bytes(5 * MIB + 8192),
        },
        Pages {
            from: Bytes(20 * MIB),
            size: Bytes(100 * MIB),
        },
        Pages {
            from: Bytes(size - 4096),
            size: Bytes(4096),
        },
    ];
    let layer = MemoryLayerName::try_from("point-1").expect("a name");
    let engine = place.worker("worker-0");
    let failing = Source {
        pages: pages.clone(),
        memory: memory.clone(),
        fail_after: Some(80 * MIB),
        reads: AtomicU64::new(0),
    };
    assert!(engine.save_memory(&layer, &failing).is_err());
    assert!(!place.record.whole(&AnyLayer::Memory(layer.clone())));
    let source = Source {
        pages: pages.clone(),
        memory: memory.clone(),
        fail_after: None,
        reads: AtomicU64::new(0),
    };
    engine.save_memory(&layer, &source).expect("save");
    let total: u64 = pages.iter().map(|run| run.size.0).sum();
    let read = source.reads.load(Ordering::SeqCst);
    assert!(
        read < total,
        "the second save read {read} of {total} bytes: it did not carry on"
    );
    assert!(place.record.whole(&AnyLayer::Memory(layer.clone())));
    let other = place.worker("worker-1");
    let sink = Sink {
        memory: Mutex::new(vec![0; size as usize]),
        written: Mutex::new(Vec::new()),
        finished: AtomicBool::new(false),
    };
    other.bring_memory(&layer, &sink).expect("bring");
    assert!(sink.finished.load(Ordering::SeqCst));
    let brought = sink.memory.lock().expect("sink");
    for run in &pages {
        let range = run.from.0 as usize..(run.from.0 + run.size.0) as usize;
        assert!(brought[range.clone()] == memory[range], "a run differs");
    }
    let written: u64 = sink
        .written
        .lock()
        .expect("sink")
        .iter()
        .map(|(_, len)| len)
        .sum();
    assert_eq!(written, total);
    assert!(brought[4096..3 * 4096].iter().all(|byte| *byte == 0));
    let missing = MemoryLayerName::try_from("nothing").expect("a name");
    assert!(matches!(
        other.bring_memory(&missing, &sink),
        Err(EngineError::NoSuchLayer(_))
    ));
}

#[test]
fn an_imported_file_is_a_base_layer() {
    let place = Place::small();
    let size = 24 * MIB;
    let image = place.dir.path().join("image.ext4");
    let mut content = vec![0u8; size as usize];
    for (at, len) in [
        (0u64, 8192usize),
        (MIB + 512, 3 * 4096),
        (10 * MIB, 2 * MIB as usize),
    ] {
        content[at as usize..at as usize + len].copy_from_slice(&pattern(at, len));
    }
    std::fs::write(&image, &content).expect("an image");
    let engine = place.worker("worker-0");
    let imported = engine
        .import(&LayerName::from("image"), Path::new(&image))
        .expect("import");
    assert_eq!(imported.size, size);
    assert!(imported.data < 3 * MIB);
    assert!(
        place
            .record
            .whole(&AnyLayer::Disk(LayerName::from("image")))
    );
    place.record.put("v", size, &["image"], Some("v-0"), None);
    let other = place.worker("worker-1");
    let disk = other.warm(&VolumeName::from("v")).expect("warm");
    let mut model = Model { bytes: content };
    model.check(&disk);
    scribble(&mut model, &disk, 3, 100);
    model.check(&disk);
    place.record.put("w", size, &["image"], Some("w-0"), None);
    let local = engine
        .warm(&VolumeName::from("w"))
        .expect("warm where it was imported");
    let read_before = place.pool.read_bytes();
    let mut whole = vec![0; size as usize];
    local.read(0, &mut whole).expect("a read");
    assert_eq!(
        place.pool.read_bytes(),
        read_before,
        "the importing worker read the pool"
    );
}
