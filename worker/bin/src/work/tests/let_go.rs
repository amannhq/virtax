use super::*;

/// A worker alone, with the host module stood in for and a storage server
/// that answers, for tests that drive the worker's own steps one by one.
struct Alone {
    worker: Worker<Local, FakeProcesses>,
    memory: FakeMemory,
    stop: CancellationToken,
    _directory: tempfile::TempDir,
}

impl Alone {
    fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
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
        let memory = FakeMemory::default();
        let worker = Worker::new(Parts {
            cluster: local.clone(),
            link: Link::open(link_at, local),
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
            stop,
            _directory: directory,
        }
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
