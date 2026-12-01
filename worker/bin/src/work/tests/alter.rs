use super::*;

fn did_of(processes: &FakeProcesses, id: &str) -> Vec<Did> {
    processes
        .running
        .lock()
        .unwrap()
        .values()
        .find_map(|(_, vmm)| {
            let held = vmm.0.lock().unwrap();
            held.holding
                .as_ref()
                .filter(|(machine, _)| machine.id == id)
                .map(|_| held.did.clone())
        })
        .unwrap_or_default()
}

async fn until_did(processes: &FakeProcesses, id: &str, done: impl Fn(&[Did]) -> bool) -> Vec<Did> {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let did = did_of(processes, id);
            if done(&did) {
                return did;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the vmm of {id} did not get there: {:?}",
            did_of(processes, id)
        )
    })
}

fn began(nets: &[&str], mounts: &[&str]) -> Did {
    Did::Began {
        nets: nets.iter().map(|net| (*net).to_owned()).collect(),
        mounts: mounts.iter().map(|mount| (*mount).to_owned()).collect(),
    }
}

fn after(did: &[Did], first: &Did, then: &Did) -> bool {
    did.iter()
        .position(|one| one == first)
        .is_some_and(|at| did[at + 1..].contains(then))
}

fn begin_mounting(machine: &str, blocks: &[&str]) -> Vec<u8> {
    let mut begin = init::BeginRequest::decode(begin_of(machine, &[]).as_slice()).unwrap();
    begin.mounts = blocks
        .iter()
        .map(|block| init::Mount {
            block: (*block).to_owned(),
            at: format!("/{block}"),
        })
        .collect();
    begin.encode_to_vec()
}

struct Watched {
    local: Arc<Local>,
    registered: Mutex<Vec<Change>>,
}

impl Cluster for Watched {
    fn node(&self) -> &NodeName {
        self.local.node()
    }

    fn state(&self) -> State {
        self.local.state()
    }

    fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.local.changes()
    }

    fn position(&self) -> u64 {
        self.local.position()
    }

    fn register(&self, change: Change) {
        self.registered.lock().unwrap().push(change.clone());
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
}

impl Watched {
    fn waits(&self) -> Vec<String> {
        self.registered
            .lock()
            .unwrap()
            .iter()
            .filter_map(|change| match change {
                Change::Waiting { why, .. } => Some(why.clone().unwrap_or_default()),
                _ => None,
            })
            .collect()
    }
}

struct Trial {
    directory: tempfile::TempDir,
    local: Arc<Local>,
    cluster: Arc<Watched>,
    stop: CancellationToken,
    here: Arc<Mutex<Here>>,
    processes: Arc<FakeProcesses>,
    serving: tokio::task::JoinHandle<Result<(), virtax_program::Error>>,
    working: tokio::task::JoinHandle<anyhow::Result<()>>,
}

fn change_machine(local: &Local, change: &dyn Fn(&mut Machine)) {
    local
        .change(|state| {
            if let Some(m) = state.machines.get_mut(&MachineId::from("m")) {
                change(m);
            }
        })
        .unwrap();
}

impl Trial {
    async fn end(self) {
        self.stop.cancel();
        self.working.await.unwrap().unwrap();
        let _ = self.serving.await;
    }
}

async fn running(most: Option<crate::state::Most>) -> Trial {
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
    let here: Arc<Mutex<Here>> = Arc::default();
    let serving = {
        let (at, stop, storage) = (
            link_at.clone(),
            stop.clone(),
            FakeStorage {
                cluster: local.clone(),
                kept: Arc::default(),
                here: here.clone(),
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
    let processes = Arc::new(FakeProcesses::default());
    for volume in ["m.root", "m.data"] {
        want(
            &local,
            Want::Volume {
                volume: volume.into(),
                size: 64 * MIB,
                over: Vec::new(),
            },
        )
        .await;
    }
    want(
        &local,
        Want::Create {
            machine: "m".into(),
            shape: Shape {
                cpus: 1,
                memory: 64 * MIB,
                boot: "root".into(),
                nets: eth0("10.64.0.3"),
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
    change_machine(&local, &|m| {
        m.begin = Some(begin_mounting("m", &[]));
        m.most = most;
    });
    let cluster = Arc::new(Watched {
        local: local.clone(),
        registered: Mutex::default(),
    });
    let worker = Worker::new(Parts {
        cluster: cluster.clone(),
        link: Link::open(link_at, cluster.clone()),
        memory: Arc::new(FakeMemory::default()),
        processes: processes.clone(),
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
    let working = tokio::spawn(worker.work(stop.clone()));
    want(&local, phase_of("m", Phase::Running)).await;
    Trial {
        directory,
        local,
        cluster,
        stop,
        here,
        processes,
        serving,
        working,
    }
}

#[tokio::test]
async fn blocks_and_nets_come_and_go_while_the_machine_runs_and_init_lets_go_of_a_block_first() {
    let trial = running(None).await;
    let (directory, local, here, processes) = (
        trial.directory.path().to_owned(),
        trial.local.clone(),
        trial.here.clone(),
        trial.processes.clone(),
    );
    let change = |change: &dyn Fn(&mut Machine)| change_machine(&local, change);
    until_did(&processes, "m", |did| did.contains(&began(&["eth0"], &[]))).await;

    change(&|m| {
        m.disks.push(Disk {
            name: "data".into(),
            volume: "m.data".into(),
        });
        m.begin = Some(begin_mounting("m", &["data"]));
    });
    let plugged = Did::Plugged("data".into());
    let mounted = began(&["eth0"], &["data"]);
    until_did(&processes, "m", |did| after(did, &plugged, &mounted)).await;

    local
        .change(|state| {
            if let Some(volume) = state.volumes.get_mut(&VolumeName::from("m.data")) {
                volume.size = 128 * MIB;
            }
        })
        .unwrap();
    let grown = ("m.data".to_owned(), 128 * MIB);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !here.lock().unwrap().grown.contains(&grown) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the grown volume is ordered served at its new size");
    change(&|_| {});
    tokio::time::sleep(Duration::from_millis(200)).await;
    let orders = here.lock().unwrap().grown.clone();
    assert_eq!(
        orders.iter().filter(|order| **order == grown).count(),
        1,
        "{orders:?}"
    );

    change(&|m| {
        m.shape.nets.push(Net {
            name: "eth1".into(),
            address: "10.64.1.3".into(),
        });
    });
    let plugged = Did::Plugged("eth1".into());
    let set = began(&["eth0", "eth1"], &["data"]);
    until_did(&processes, "m", |did| after(did, &plugged, &set)).await;
    let held: HeldMachine = serde_json::from_slice::<BTreeMap<String, HeldMachine>>(
        &std::fs::read(directory.join("held.json")).unwrap(),
    )
    .unwrap()["m"]
        .clone();
    assert_eq!(held.taps.len(), 2);
    assert_eq!(
        held.volumes,
        vec![VolumeName::from("m.root"), "m.data".into()]
    );

    processes
        .silent
        .store(true, std::sync::atomic::Ordering::Release);
    change(&|m| {
        m.disks.retain(|disk| disk.name != BlockName::from("data"));
        m.begin = Some(begin_mounting("m", &[]));
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    change(&|_| {});
    tokio::time::sleep(Duration::from_millis(500)).await;
    let unplugged = Did::Unplugged("data".into());
    assert!(!did_of(&processes, "m").contains(&unplugged));
    assert!(!here.lock().unwrap().dropped.contains(&"m.data".to_owned()));
    processes
        .silent
        .store(false, std::sync::atomic::Ordering::Release);
    let let_go = began(&["eth0", "eth1"], &[]);
    until_did(&processes, "m", |did| did.contains(&let_go)).await;
    change(&|_| {});
    until_did(&processes, "m", |did| after(did, &let_go, &unplugged)).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !here.lock().unwrap().dropped.contains(&"m.data".to_owned()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the volume of the block that left is dropped");

    change(&|m| m.shape.nets.retain(|net| net.name != NetName::from("eth1")));
    let unplugged = Did::Unplugged("eth1".into());
    let unset = began(&["eth0"], &[]);
    until_did(&processes, "m", |did| after(did, &unplugged, &unset)).await;
    change(&|_| {});
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let held: BTreeMap<String, HeldMachine> =
                serde_json::from_slice(&std::fs::read(directory.join("held.json")).unwrap())
                    .unwrap();
            if held["m"].taps.len() == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the tap of the net that left is taken away");

    want(
        &local,
        Want::Want {
            machine: "m".into(),
            phase: Phase::Paused,
        },
    )
    .await;
    want(&local, phase_of("m", Phase::Paused)).await;
    change(&|m| {
        m.shape.nets.push(Net {
            name: "eth2".into(),
            address: "10.64.2.3".into(),
        });
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let plugged = Did::Plugged("eth2".into());
    assert!(!did_of(&processes, "m").contains(&plugged));
    want(
        &local,
        Want::Want {
            machine: "m".into(),
            phase: Phase::Running,
        },
    )
    .await;
    want(&local, phase_of("m", Phase::Running)).await;
    let set = began(&["eth0", "eth2"], &[]);
    until_did(&processes, "m", |did| after(did, &plugged, &set)).await;

    trial.end().await;
}

#[tokio::test]
async fn a_running_machine_is_resized_up_and_down_within_its_most_once_for_each_size() {
    let most = crate::state::Most {
        cpus: 4,
        memory: 256 * MIB,
    };
    let trial = running(Some(most)).await;
    let regions = trial.local.state().machines[&MachineId::from("m")]
        .regions
        .clone();
    assert_eq!(
        regions.iter().map(|region| region.size).sum::<u64>(),
        256 * MIB
    );

    change_machine(&trial.local, &|m| {
        m.shape.cpus = 3;
        m.shape.memory = 192 * MIB;
    });
    let up = Did::Resized {
        cpus: 3,
        memory: 192 * MIB,
    };
    until_did(&trial.processes, "m", |did| did.contains(&up)).await;

    change_machine(&trial.local, &|m| {
        m.shape.cpus = 1;
        m.shape.memory = 128 * MIB;
    });
    let down = Did::Resized {
        cpus: 1,
        memory: 128 * MIB,
    };
    until_did(&trial.processes, "m", |did| did.contains(&down)).await;

    change_machine(&trial.local, &|m| m.shape.cpus = 8);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !trial
            .cluster
            .waits()
            .iter()
            .any(|why| why.contains("cannot be changed to 8 processors"))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("why the machine is not resized is said");
    let resized = did_of(&trial.processes, "m")
        .into_iter()
        .filter(|did| matches!(did, Did::Resized { .. }))
        .count();
    assert_eq!(resized, 2);

    change_machine(&trial.local, &|m| m.shape.cpus = 1);
    tokio::time::timeout(Duration::from_secs(10), async {
        while trial
            .cluster
            .waits()
            .last()
            .is_none_or(|why| !why.is_empty())
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the wait is said to be over");
    let waits = trial.cluster.waits();
    assert_eq!(waits.len(), 2, "{waits:?}");
    trial.end().await;
}
