//! Giving up layers and regions in the host module, which frees their pages
//! before it returns, while other work goes on.

use std::sync::atomic::AtomicU64;

use super::*;

/// A worker that is not running, and its shared part: what the give-ups use.
fn alone(
    directory: &tempfile::TempDir,
) -> (Arc<Local>, FakeMemory, Arc<Shared<Local, FakeProcesses>>) {
    let local = Arc::new(
        Local::open(
            "worker-0".into(),
            directory.path().join("record.json"),
            || State::new(64 * MIB, Vec::new()),
        )
        .unwrap(),
    );
    let memory = FakeMemory::default();
    let worker = Worker::new(Parts {
        cluster: local.clone(),
        link: Link::open(directory.path().join("link.sock"), local.clone()),
        memory: Arc::new(memory.clone()),
        processes: Arc::new(FakeProcesses::default()),
        paths: Paths {
            vmm: "virtax-vmm".into(),
            vmms: directory.path().join("vmm"),
            blocks: directory.path().join("blocks.sock"),
            held: directory.path().join("held.json"),
            taps: "vx".into(),
        },
        spare: 0,
        sockets: Sockets::default(),
        maker: None,
        network: None,
        nets: nets(),
    })
    .unwrap();
    (local, memory, worker.shared())
}

/// Layer `name` in the host module and listed here by the cluster, whole.
fn listed_here(local: &Local, memory: &FakeMemory, name: &str) -> MemoryLayerName {
    let layer = MemoryLayerName::from(name);
    memory.0.lock().unwrap().layers.insert(layer.clone());
    local
        .change(|state| {
            state.memory.insert(
                layer.clone(),
                crate::state::MemoryLayer {
                    size: 4096,
                    segments: Vec::new(),
                    whole: true,
                    here: ["worker-0".into()].into(),
                },
            );
        })
        .unwrap();
    layer
}

fn in_module(memory: &FakeMemory, layer: &MemoryLayerName) -> bool {
    memory.0.lock().unwrap().layers.contains(layer)
}

/// The pass that gives up unused layers reads what is used once, then
/// forgets layer by layer, each as slow as it is large: a task that marks a
/// layer it is about to use after that reading (a wake bringing it) keeps
/// it, since each forget checks again right before it.
#[tokio::test]
async fn a_layer_a_task_comes_to_use_after_the_pass_read_what_is_used_is_not_forgotten() {
    let directory = tempfile::tempdir().unwrap();
    let (local, memory, shared) = alone(&directory);
    let layer = listed_here(&local, &memory, "m.wake");
    let (state, forgettable) = shared.unused_now();
    assert_eq!(
        forgettable,
        vec![layer.clone()],
        "unused when the pass reads"
    );
    *lock(&shared.using).entry(layer.clone()).or_default() += 1;
    shared.give_up_now(&state, forgettable).unwrap();
    assert!(in_module(&memory, &layer), "a task uses it now: it is kept");
    assert!(
        !local
            .registered()
            .iter()
            .any(|change| matches!(change, Change::Gone { .. })),
        "and it is not said gone"
    );
    lock(&shared.using).remove(&layer);
    let (state, forgettable) = shared.unused_now();
    shared.give_up_now(&state, forgettable).unwrap();
    assert!(!in_module(&memory, &layer), "unused again, it is given up");
}

/// A task that marks a layer while its forget is under way waits for that
/// forget to end, and then finds the layer gone, and brings it: it never
/// goes on with a layer that is leaving the module.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_that_comes_to_use_a_layer_being_forgotten_waits_for_the_forget_and_finds_it_gone() {
    let directory = tempfile::tempdir().unwrap();
    let (local, memory, shared) = alone(&directory);
    let layer = listed_here(&local, &memory, "m.leaving");
    memory.0.lock().unwrap().gives_up_takes = Some(Duration::from_millis(400));
    let (state, forgettable) = shared.unused_now();
    let giving_up = {
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || shared.give_up_now(&state, forgettable))
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    *lock(&shared.using).entry(layer.clone()).or_default() += 1;
    let started = Instant::now();
    shared.forgotten(std::slice::from_ref(&layer)).await;
    assert!(
        started.elapsed() >= Duration::from_millis(250),
        "it waited for the forget under way: {:?}",
        started.elapsed()
    );
    assert!(
        !in_module(&memory, &layer),
        "and finds it gone, to be brought"
    );
    giving_up.join().unwrap().unwrap();
}

/// Sweeping regions left over removes them, which frees their pages, with
/// the left-overs' lock released: a task that keeps another left-over
/// meanwhile does not wait for the removal.
#[tokio::test(flavor = "multi_thread")]
async fn a_left_over_kept_while_others_are_swept_does_not_wait_for_their_removal() {
    let directory = tempfile::tempdir().unwrap();
    let (_local, memory, shared) = alone(&directory);
    let region = |name: &str| HeldRegion {
        name: RegionName::from(name),
        at: 0,
        size: 4096,
        under: Vec::new(),
        own: MemoryLayerName::from(format!("{name}.own").as_str()),
    };
    memory.0.lock().unwrap().regions.insert(
        RegionName::from("left-1"),
        (Vec::new(), MemoryLayerName::from("left-1.own")),
    );
    shared.leave_over(&MachineId::from("m-1"), &region("left-1"));
    memory.0.lock().unwrap().gives_up_takes = Some(Duration::from_millis(400));
    let sweeping = {
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || shared.sweep_left_over())
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    let started = Instant::now();
    shared.leave_over(&MachineId::from("m-2"), &region("left-2"));
    let took = started.elapsed();
    sweeping.join().unwrap();
    assert!(
        took < Duration::from_millis(100),
        "keeping a left-over did not wait for the sweep's removal: {took:?}"
    );
    let left = lock(&shared.left_over);
    assert!(
        !left.contains_key(&MachineId::from("m-1")),
        "the swept one is gone"
    );
    assert!(
        left.contains_key(&MachineId::from("m-2")),
        "the one kept meanwhile stays"
    );
}

/// Regions made for a coming machine's pages are let go of on a blocking
/// thread: the runtime's own thread goes on with other work meanwhile.
#[tokio::test(flavor = "current_thread")]
async fn letting_go_of_a_coming_machines_regions_leaves_the_runtime_to_other_work() {
    let directory = tempfile::tempdir().unwrap();
    let (_local, memory, shared) = alone(&directory);
    memory.0.lock().unwrap().regions.insert(
        RegionName::from("coming-1"),
        (Vec::new(), MemoryLayerName::from("coming-1.own")),
    );
    memory.0.lock().unwrap().gives_up_takes = Some(Duration::from_millis(300));
    let ticks = Arc::new(AtomicU64::new(0));
    let ticking = {
        let ticks = Arc::clone(&ticks);
        tokio::spawn(async move {
            loop {
                ticks.fetch_add(1, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    };
    tokio::task::yield_now().await;
    let before = ticks.load(Ordering::Relaxed);
    shared
        .let_go_of(
            &MachineId::from("m"),
            &[HeldRegion {
                name: RegionName::from("coming-1"),
                at: 0,
                size: 4096,
                under: Vec::new(),
                own: MemoryLayerName::from("coming-1.own"),
            }],
        )
        .await;
    let during = ticks.load(Ordering::Relaxed) - before;
    ticking.abort();
    assert!(
        during >= 20,
        "other work went on while the region was removed: {during} ticks in 300 ms"
    );
}
