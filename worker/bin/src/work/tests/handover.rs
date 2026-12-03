use super::*;

/// The cluster of worker-0, with worker-1 reached through a fake that writes down what it is asked.
pub(super) struct Peered {
    pub(super) local: Arc<Local>,
    pub(super) peer: PathBuf,
}

impl Cluster for Peered {
    fn node(&self) -> &NodeName {
        self.local.node()
    }

    fn state(&self) -> Arc<State> {
        self.local.state()
    }

    fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.local.changes()
    }

    fn position(&self) -> u64 {
        self.local.position()
    }

    fn register(&self, change: Change) {
        self.local.register(change);
    }

    async fn decide(&self, change: Change) -> Result<(), String> {
        self.local.decide(change).await
    }

    async fn grant(
        &self,
        layer: &crate::state::AnyLayer,
    ) -> Result<crate::state::Placed, crate::state::Refused> {
        self.local.grant(layer).await
    }

    async fn usage(&self, usage: virtax_cluster::Usage) {
        self.local.usage(usage).await;
    }

    fn peer(&self, _worker: &NodeName) -> Option<crate::peers::Client> {
        let traced = virtax_program::telemetry::grpc::traced_channel(
            virtax_program::unix_channel(self.peer.clone()),
            crate::proto::METHODS,
            virtax_program::telemetry::grpc::always_traced,
        );
        Some(
            crate::proto::workers_client::WorkersClient::with_interceptor(
                traced,
                virtax_cluster::proof::NodeProof::default().carry(),
            ),
        )
    }
}

/// What worker-1 was asked while machine `m` moved to it from worker-0.
struct Handed {
    comings: Vec<crate::proto::Coming>,
    /// How each expect said the machine is built.
    expected: Vec<Option<vmm::AsBuilt>>,
}

/// Moves machine `m` from worker-0, whose vmm says it is built as `built`,
/// to a worker-1 that writes down what it is asked.
async fn hand_over(built: Option<vmm::AsBuilt>) -> Handed {
    let directory = tempfile::tempdir().unwrap();
    let local = Arc::new(
        Local::open(
            "worker-0".into(),
            directory.path().join("record.json"),
            || {
                State::new(
                    64 * MIB,
                    vec![Stretch {
                        on: "pool".into(),
                        from: 0,
                        to: 1 << 30,
                    }],
                )
            },
        )
        .unwrap(),
    );
    let stop = CancellationToken::new();
    let link_at = directory.path().join("link.sock");
    let serving = {
        let (at, stop, storage) = (
            link_at.clone(),
            stop.clone(),
            FakeStorage {
                cluster: local.clone(),
                kept: Arc::default(),
                here: Arc::default(),
                lives: Arc::default(),
            },
        );
        tokio::spawn(async move {
            virtax_program::serve_unix(
                tonic::transport::Server::builder().add_service(StorageLinkServer::new(storage)),
                &at,
                stop,
            )
            .await
        })
    };
    let peer_at = directory.path().join("worker-1.sock");
    let (peers, mut asked) = crate::peers::peers();
    let peer_serving = {
        let (at, stop) = (peer_at.clone(), stop.clone());
        tokio::spawn(async move {
            virtax_program::serve_unix(
                tonic::transport::Server::builder().add_service(
                    crate::proto::workers_server::WorkersServer::new(super::TakesPages(
                        peers,
                        Arc::default(),
                    )),
                ),
                &at,
                stop,
            )
            .await
        })
    };
    let comings = Arc::new(Mutex::new(Vec::<crate::proto::Coming>::new()));
    let expected = Arc::new(Mutex::new(Vec::<Option<vmm::AsBuilt>>::new()));
    let answering = {
        let (comings, expected) = (comings.clone(), expected.clone());
        tokio::spawn(async move {
            while let Some(asking) = asked.recv().await {
                match asking.asked {
                    crate::peers::Asked::Bring(coming) => comings.lock().unwrap().push(coming),
                    crate::peers::Asked::Expect { built, .. } => {
                        expected.lock().unwrap().push(built);
                    }
                    _ => {}
                }
                let _ = asking.answer.send(Ok(()));
            }
        })
    };
    let processes = Arc::new(FakeProcesses::default());
    let memory = FakeMemory::default();
    memory.0.lock().unwrap().written = vec![512 << 20, 1 << 20];
    let sockets = Sockets::default();
    want(
        &local,
        Want::Volume {
            volume: "m.root".into(),
            size: 64 * MIB,
            over: Vec::new(),
        },
    )
    .await;
    want(
        &local,
        Want::Create {
            machine: "m".into(),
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
            disks: vec![Disk {
                name: "root".into(),
                volume: "m.root".into(),
            }],
        },
    )
    .await;
    let worker = Worker::new(Parts {
        cluster: Arc::new(Peered {
            local: local.clone(),
            peer: peer_at,
        }),
        link: Link::open(link_at, local.clone()),
        memory: Arc::new(memory.clone()),
        processes: processes.clone(),
        paths: Paths {
            vmm: "virtax-vmm".into(),
            vmms: directory.path().join("vmm"),
            blocks: directory.path().join("blocks.sock"),
            held: directory.path().join("held.json"),
            taps: "vx".into(),
        },
        spare: 1,
        sockets: sockets.clone(),
        maker: None,
        network: None,
        nets: nets(),
    })
    .unwrap();
    let working = tokio::spawn(worker.work(stop.clone()));
    want(&local, phase_of("m", Phase::Running)).await;
    for (_, vmm) in processes.running.lock().unwrap().values() {
        vmm.0.lock().unwrap().built.clone_from(&built);
    }

    local
        .change(|state| {
            if let Some(m) = state.machines.get_mut(&MachineId::from("m")) {
                m.moving = Some("worker-1".into());
            }
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while local.state().machines[&MachineId::from("m")].on != Some("worker-1".into()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the machine is handed over to worker-1");

    stop.cancel();
    working.await.unwrap().unwrap();
    let _ = serving.await;
    let _ = peer_serving.await;
    answering.abort();
    let comings = comings.lock().unwrap().clone();
    let expected = expected.lock().unwrap().clone();
    Handed { comings, expected }
}

#[tokio::test]
async fn only_the_hand_over_gives_the_machines_address_to_the_worker_it_moves_to() {
    let Handed { comings, .. } = hand_over(None).await;
    let [last] = comings.as_slice() else {
        panic!(
            "worker-1 is told to bring what of the machine is in the pool once, at the hand-over: the rounds send its memory straight; it was told {} times",
            comings.len()
        );
    };
    assert!(
        last.handed_over,
        "the hand-over, once the machine is held still and its disks let go, gives worker-1 its address"
    );
}

/// The worker a machine moves to is told how the machine is built, as its
/// vmm here says, so that it builds the vmm it keeps for it ahead the same.
#[tokio::test]
async fn the_worker_a_machine_moves_to_is_told_how_its_vmm_here_has_it_built() {
    let built = vmm::AsBuilt {
        memory: 64 * MIB,
        room_cpus: 2,
        room_memory: 128 * MIB,
        queues: 2,
        present: vec![0],
        reporting: true,
        blocks: vec![vmm::BlockQueues {
            name: "root".into(),
            queues: 2,
        }],
        assets: Some("the assets the machine sees".into()),
    };
    let Handed { expected, .. } = hand_over(Some(built.clone())).await;
    assert_eq!(
        expected,
        vec![Some(built)],
        "worker-1 is asked once to expect the machine, told how it is built here"
    );
}

/// A vmm that does not say how its machine is built leaves the worker it
/// moves to without it: that worker then takes and starts the machine.
#[tokio::test]
async fn a_vmm_that_does_not_say_how_its_machine_is_built_sends_nothing_ahead() {
    let Handed { expected, .. } = hand_over(None).await;
    assert_eq!(
        expected,
        vec![None],
        "worker-1 is asked once to expect the machine, told nothing of how it is built"
    );
}

/// A cluster that writes down every report its worker makes, then passes it
/// on.
pub(super) struct Recorded {
    pub(super) inner: Peered,
    pub(super) seen: Arc<Mutex<Vec<Change>>>,
}

impl Recorded {
    /// The reports of `machine` that said it stopped.
    pub(super) fn stopped(seen: &Mutex<Vec<Change>>, machine: &str) -> Vec<Change> {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|change| {
                matches!(change, Change::Transition { machine: id, to: Phase::Stopped, .. } if id.0 == machine)
            })
            .cloned()
            .collect()
    }
}

impl Cluster for Recorded {
    fn node(&self) -> &NodeName {
        self.inner.node()
    }

    fn state(&self) -> Arc<State> {
        self.inner.state()
    }

    fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.inner.changes()
    }

    fn position(&self) -> u64 {
        self.inner.position()
    }

    fn register(&self, change: Change) {
        self.seen.lock().unwrap().push(change.clone());
        self.inner.register(change);
    }

    async fn decide(&self, change: Change) -> Result<(), String> {
        self.seen.lock().unwrap().push(change.clone());
        self.inner.decide(change).await
    }

    async fn grant(
        &self,
        layer: &crate::state::AnyLayer,
    ) -> Result<crate::state::Placed, crate::state::Refused> {
        self.inner.grant(layer).await
    }

    async fn usage(&self, usage: virtax_cluster::Usage) {
        self.inner.usage(usage).await;
    }

    fn peer(&self, worker: &NodeName) -> Option<crate::peers::Client> {
        self.inner.peer(worker)
    }
}
