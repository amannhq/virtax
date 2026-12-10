use super::*;

/// A worker alone, with the host module stood in for and a storage server
/// that answers, for tests that drive the worker's own steps one by one.
struct Alone {
    worker: Worker<Local, FakeProcesses>,
    memory: FakeMemory,
    local: Arc<Local>,
    stop: CancellationToken,
    directory: tempfile::TempDir,
}

impl Alone {
    fn start() -> Self {
        Self::start_over(tempfile::tempdir().unwrap(), FakeMemory::default())
    }

    /// A worker started again over `directory` (what it holds, what is left
    /// over) and a host module that kept what it held.
    fn start_over(directory: tempfile::TempDir, memory: FakeMemory) -> Self {
        let local = Arc::new(
            Local::open(
                "worker-0".into(),
                directory.path().join("record.json"),
                || State::new(64 * MIB, Vec::new()),
            )
            .unwrap(),
        );
        let stop = CancellationToken::new();
        let link_at = directory.path().join("link.sock");
        let storage = FakeStorage {
            cluster: local.clone(),
            kept: Arc::default(),
            here: Arc::default(),
            lives: Arc::default(),
        };
        let (at, serving_stop) = (link_at.clone(), stop.clone());
        tokio::spawn(async move {
            virtax_program::serve_unix(
                tonic::transport::Server::builder().add_service(StorageLinkServer::new(storage)),
                &at,
                serving_stop,
            )
            .await
        });
        let worker = Worker::new(Parts {
            cluster: local.clone(),
            link: Link::open(link_at, local.clone()),
            memory: Arc::new(memory.clone()),
            processes: Arc::new(FakeProcesses::default()),
            paths: Paths {
                vmm: "virtax-vmm".into(),
                vmms: directory.path().join("vmm"),
                blocks: directory.path().join("blocks.sock"),
                held: directory.path().join("held.json"),
                taps: "vx".into(),
            },
            spare: 1,
            sockets: Sockets::default(),
            maker: None,
            network: None,
            nets: nets(),
        })
        .unwrap();
        Self {
            worker,
            memory,
            local,
            stop,
            directory,
        }
    }

    /// Stops this worker and starts another over what it left.
    fn started_again(mut self) -> Self {
        let directory = std::mem::replace(&mut self.directory, tempfile::tempdir().unwrap());
        let memory = self.memory.clone();
        drop(self);
        Self::start_over(directory, memory)
    }

    /// Places machine `id` in the cluster's state: on `on`, in `phase`.
    fn place(&self, id: &MachineId, on: Option<&str>, phase: Phase) {
        self.local
            .change(|state| {
                state.machines.insert(
                    id.clone(),
                    Machine {
                        most: None,
                        shape: Shape {
                            cpus: 1,
                            memory: 64 * MIB,
                            boot: "root".into(),
                            nets: Vec::new(),
                        },
                        boot: Boot::Kernel {
                            kernel: "/kernel".into(),
                            command_line: String::new(),
                            assets: None,
                        },
                        disks: Vec::new(),
                        on: on.map(NodeName::from),
                        phase,
                        wanted: phase,
                        from: None,
                        begin: None,
                        regions: Vec::new(),
                        moving: None,
                        gently: None,
                        held_still_at_most: None,
                        arriving: None,
                    },
                );
            })
            .unwrap();
    }

    fn forget_machine(&self, id: &MachineId) {
        self.local
            .change(|state| {
                state.machines.remove(id);
            })
            .unwrap();
    }

    /// What is kept for machine `id`: each entry's layers and why.
    fn kept(&self, id: &MachineId) -> Vec<(Vec<MemoryLayerName>, Option<String>)> {
        crate::work::left_over::load(&crate::work::left_over::path(
            &self.directory.path().join("held.json"),
        ))
        .get(id)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| (entry.under.clone(), entry.kept.clone()))
                .collect()
        })
        .unwrap_or_default()
    }

    /// A layer brought here for a coming machine, as from the pool.
    fn brought(&self, name: &str) -> MemoryLayerName {
        let layer = MemoryLayerName::from(name);
        self.memory.receive(&layer, 64 * MIB).unwrap();
        layer
    }

    /// A region made for a coming machine's pages over `under`.
    fn made_over(&self, under: &MemoryLayerName, own: &str) -> HeldRegion {
        let made = self
            .memory
            .create(64 * MIB, std::slice::from_ref(under), &own.into())
            .unwrap();
        HeldRegion {
            name: made.name,
            at: 0,
            size: 64 * MIB,
            under: made.under,
            own: made.own,
        }
    }

    fn hand(&self) -> Hand<Local, FakeProcesses> {
        Hand {
            shared: Arc::clone(&self.worker.shared),
            running: None,
            using: Vec::new(),
            stopping: CancellationToken::new(),
            at: 0,
            triggered: None,
            still: None,
            attempt: String::new(),
            again: 0,
            slowed: None,
            stalls: 0,
            fresh: 0,
        }
    }

    /// The regions and layers the host module still has.
    fn left_in_module(&self) -> (usize, BTreeSet<MemoryLayerName>) {
        let module = self.memory.0.lock().unwrap();
        (module.regions.len(), module.layers.clone())
    }
}

impl Drop for Alone {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// A region made for a coming machine's pages and let go, as when its
/// machine is no longer on its way here, takes with it the layer brought for
/// it to lie on: the host module holds nothing of the machine afterwards.
#[tokio::test]
async fn a_region_let_go_gives_up_the_layers_it_lay_on() {
    let alone = Alone::start();
    let id = MachineId::from("mch_a");
    let under = alone.brought("mch_a.18ed0001");
    let region = alone.made_over(&under, "mch_a.18ed0002");
    alone.worker.shared.let_go_of(&id, &[region]).await;
    assert_eq!(
        alone.left_in_module(),
        (0, BTreeSet::new()),
        "the region and the layer under it are gone from the host module"
    );
}

/// A region still mapped when it is let go is left over; once nothing maps
/// it, it is removed with the layer it lay on.
#[tokio::test]
async fn a_left_over_region_removed_gives_up_the_layers_it_lay_on() {
    let alone = Alone::start();
    let id = MachineId::from("mch_b");
    let under = alone.brought("mch_b.18ed0001");
    let region = alone.made_over(&under, "mch_b.18ed0002");
    alone.memory.0.lock().unwrap().in_use = Some(Arc::new(|| true));
    alone.worker.shared.let_go_of(&id, &[region]).await;
    assert_eq!(
        alone.left_in_module(),
        (1, BTreeSet::from([under.clone()])),
        "a region still mapped is left over, with the layer under it"
    );
    alone.memory.0.lock().unwrap().in_use = None;
    alone.worker.shared.sweep_left_over();
    assert_eq!(
        alone.left_in_module(),
        (0, BTreeSet::new()),
        "the region left over and the layer under it are gone once nothing maps it"
    );
}

/// The layers brought here ahead of a machine that is then not coming are
/// given up when it is forgotten, though no region was made over them.
#[tokio::test]
async fn an_expected_machine_forgotten_gives_up_the_layers_brought_for_it() {
    let alone = Alone::start();
    let id = MachineId::from("mch_c");
    let brought = alone.brought("mch_c.18ed0001");
    lock(&alone.worker.shared.expecting).insert(
        id.clone(),
        Expected {
            from: NodeName::from("worker-1"),
            attempt: String::new(),
            built: None,
            nets: Vec::new(),
            vmm: None,
            layers: BTreeSet::from([brought]),
            carried: None,
            shows: false,
        },
    );
    alone
        .hand()
        .forget_coming(&id, &NodeName::from("worker-1"))
        .await;
    assert_eq!(
        alone.left_in_module(),
        (0, BTreeSet::new()),
        "the layer brought for the machine is gone from the host module"
    );
}

/// A region let go for a machine placed here that has not run here yet keeps
/// the layer it lay on for the machine, said with why; once the machine runs
/// here its own regions hold that layer, and when it stops the layer goes with
/// its region: nothing is left in the host module.
#[tokio::test]
async fn layers_kept_for_a_machine_placed_here_go_with_its_own_region_when_it_has_run_and_stopped()
{
    let alone = Alone::start();
    let id = MachineId::from("mch_d");
    alone.place(&id, Some("worker-0"), Phase::Running);
    let under = alone.brought("mch_d.18ed0001");
    let region = alone.made_over(&under, "mch_d.18ed0002");
    alone.worker.shared.let_go_of(&id, &[region]).await;
    assert_eq!(
        alone.kept(&id),
        vec![(
            vec![under.clone()],
            Some("it is placed here and has not run here yet".to_owned())
        )],
        "the layer is kept for the machine, with why"
    );
    assert_eq!(alone.left_in_module(), (0, BTreeSet::from([under.clone()])));
    let running = alone.made_over(&under, "mch_d.18ed0003");
    lock(&alone.worker.shared.held).0.insert(
        id.clone(),
        HeldMachine {
            regions: vec![running.clone()],
            taps: Vec::new(),
            volumes: Vec::new(),
            left: Vec::new(),
        },
    );
    alone.worker.shared.sweep_left_over();
    assert!(
        alone.kept(&id).is_empty(),
        "nothing is kept once it runs here"
    );
    assert_eq!(
        alone.left_in_module(),
        (1, BTreeSet::from([under.clone()])),
        "its own region holds the layer"
    );
    alone.memory.remove(&running.name).unwrap();
    lock(&alone.worker.shared.held).0.remove(&id);
    alone.worker.shared.give_up_layers_with(
        &BTreeSet::from([running.name.clone()]),
        &BTreeSet::from([under.clone(), running.own.clone()]),
    );
    assert_eq!(
        alone.left_in_module(),
        (0, BTreeSet::new()),
        "stopped, the layer goes with its region"
    );
}

/// Layers kept for a machine are given up once it is placed elsewhere, once
/// it stops, and once it is gone: nothing is kept, nothing held.
#[tokio::test]
async fn layers_kept_for_a_machine_go_once_it_is_placed_elsewhere_stops_or_is_gone() {
    for change in ["placed elsewhere", "stopped", "gone"] {
        let alone = Alone::start();
        let id = MachineId::from("mch_e");
        alone.place(&id, Some("worker-0"), Phase::Running);
        let under = alone.brought("mch_e.18ed0001");
        let region = alone.made_over(&under, "mch_e.18ed0002");
        alone.worker.shared.let_go_of(&id, &[region]).await;
        assert_eq!(alone.kept(&id).len(), 1, "{change}: kept first");
        match change {
            "placed elsewhere" => alone.place(&id, Some("worker-1"), Phase::Running),
            "stopped" => alone.place(&id, Some("worker-0"), Phase::Stopped),
            _ => alone.forget_machine(&id),
        }
        alone.worker.shared.sweep_left_over();
        assert!(alone.kept(&id).is_empty(), "{change}: nothing kept");
        assert_eq!(
            alone.left_in_module(),
            (0, BTreeSet::new()),
            "{change}: nothing held"
        );
    }
}

/// While the worker does not follow the cluster, nothing is given up on a
/// guess: the layer is kept, and given up once it follows again.
#[tokio::test]
async fn nothing_is_given_up_while_the_worker_does_not_follow_the_cluster() {
    let alone = Alone::start();
    let id = MachineId::from("mch_f");
    let under = alone.brought("mch_f.18ed0001");
    let region = alone.made_over(&under, "mch_f.18ed0002");
    alone.local.hold(Some("a test holds it up"));
    alone.worker.shared.let_go_of(&id, &[region]).await;
    assert_eq!(
        alone.kept(&id),
        vec![(
            vec![under.clone()],
            Some("this worker does not follow the cluster yet".to_owned())
        )]
    );
    assert_eq!(alone.left_in_module(), (0, BTreeSet::from([under])));
    alone.local.hold(None);
    alone.worker.shared.sweep_left_over();
    assert!(alone.kept(&id).is_empty());
    assert_eq!(alone.left_in_module(), (0, BTreeSet::new()));
}

/// At a start: what an earlier run kept for a machine that has gone since,
/// and a region left over with the merged layers it lay on for a machine
/// removed days ago (the leftovers of worker-0 at a roll), are given up by
/// the first sweep: nothing is left in the host module.
#[tokio::test]
async fn at_a_start_what_was_kept_or_left_over_for_machines_gone_is_given_up() {
    let alone = Alone::start();
    let kept_for = MachineId::from("mch_g");
    alone.place(&kept_for, Some("worker-0"), Phase::Running);
    let under = alone.brought("mch_g.18ed0001");
    let region = alone.made_over(&under, "mch_g.18ed0002");
    alone.worker.shared.let_go_of(&kept_for, &[region]).await;
    assert_eq!(alone.kept(&kept_for).len(), 1);
    let removed = MachineId::from("mch_h");
    let merged = [
        alone.brought("mch_h.18ed0001"),
        alone.brought("mch_h.18ed0002"),
    ];
    let made = alone
        .memory
        .create(64 * MIB, &merged, &"mch_h.18ed0003".into())
        .unwrap();
    alone.worker.shared.leave_over(
        &removed,
        &HeldRegion {
            name: made.name,
            at: 0,
            size: 64 * MIB,
            under: made.under,
            own: made.own,
        },
    );
    alone.forget_machine(&kept_for);
    let alone = alone.started_again();
    alone.worker.shared.sweep_left_over();
    assert!(alone.kept(&kept_for).is_empty() && alone.kept(&removed).is_empty());
    assert_eq!(
        alone.left_in_module(),
        (0, BTreeSet::new()),
        "nothing is left in the host module"
    );
}

/// The same, the stop going through the worker's own path: a machine whose
/// layer was kept for it runs here on a region over that layer, then stops
/// (give_up_machine): its region and every layer under it go, and nothing is
/// left in the host module or kept.
#[tokio::test]
async fn a_machine_kept_for_that_runs_here_and_stops_leaves_nothing_held() {
    let alone = Alone::start();
    let id = MachineId::from("mch_i");
    alone.place(&id, Some("worker-0"), Phase::Running);
    let under = alone.brought("mch_i.18ed0001");
    let region = alone.made_over(&under, "mch_i.18ed0002");
    alone.worker.shared.let_go_of(&id, &[region]).await;
    assert_eq!(alone.kept(&id).len(), 1, "kept first");
    let running = alone.made_over(&under, "mch_i.18ed0003");
    lock(&alone.worker.shared.held).0.insert(
        id.clone(),
        HeldMachine {
            regions: vec![running],
            taps: Vec::new(),
            volumes: Vec::new(),
            left: Vec::new(),
        },
    );
    alone.worker.shared.sweep_left_over();
    assert!(alone.kept(&id).is_empty(), "nothing kept once it runs here");
    alone.place(&id, Some("worker-0"), Phase::Stopped);
    alone
        .hand()
        .give_up_machine(&id, Leaving::Stays)
        .await
        .expect("the machine is given up");
    assert!(alone.kept(&id).is_empty());
    assert_eq!(
        alone.left_in_module(),
        (0, BTreeSet::new()),
        "its region and the layer under it are gone"
    );
}
