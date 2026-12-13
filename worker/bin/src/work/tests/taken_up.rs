use super::handover::{Peered, Recorded};
use super::*;

/// A worker on its own program, beside the cluster, its storage server and
/// worker-1 that stay: how to stop it, and its work.
struct Program {
    stop: CancellationToken,
    working: tokio::task::JoinHandle<anyhow::Result<()>>,
}

fn start(
    local: &Arc<Local>,
    seen: &Arc<Mutex<Vec<Change>>>,
    peer_at: &Path,
    link_at: &Path,
    directory: &Path,
    memory: &FakeMemory,
    processes: &Arc<FakeProcesses>,
) -> Program {
    let stop = CancellationToken::new();
    let worker = Worker::new(Parts {
        cluster: Arc::new(Recorded {
            inner: Peered {
                local: local.clone(),
                peer: peer_at.to_owned(),
            },
            seen: seen.clone(),
        }),
        link: Link::open(link_at.to_owned(), local.clone()),
        memory: Arc::new(memory.clone()),
        processes: processes.clone(),
        paths: Paths {
            vmm: "virtax-vmm".into(),
            vmms: directory.join("vmm"),
            blocks: directory.join("blocks.sock"),
            held: directory.join("held.json"),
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
    Program { stop, working }
}

/// A hold cut after it froze the machine's region and before it kept what it
/// froze (the worker stopped meanwhile) leaves the region with a fresh own
/// layer that held.json does not name, the one it names frozen under it.
/// Started again, the worker takes the region up as the host module has it,
/// so a move through the rounds sends every page: those the machine wrote
/// into the fresh own layer since, whose marks the rounds' first ask takes,
/// as well as those of the layer frozen.
#[tokio::test]
async fn a_move_after_a_hold_cut_before_it_was_kept_sends_every_page_written_since() {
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
    let sent: Arc<Mutex<Vec<crate::proto::PageChunk>>> = Arc::default();
    let (peers, mut asked) = crate::peers::peers();
    let peer_serving = {
        let (at, stop, pages) = (peer_at.clone(), stop.clone(), sent.clone());
        tokio::spawn(async move {
            virtax_program::serve_unix(
                tonic::transport::Server::builder().add_service(
                    crate::proto::workers_server::WorkersServer::new(super::TakesPages(
                        peers, pages,
                    )),
                ),
                &at,
                stop,
            )
            .await
        })
    };
    let answering = tokio::spawn(async move {
        while let Some(asking) = asked.recv().await {
            if let Some(asking) = super::took_packets(asking) {
                let _ = asking.answer.send(Ok(()));
            }
        }
    });
    let processes = Arc::new(FakeProcesses::default());
    let memory = FakeMemory::default();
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
    let seen: Arc<Mutex<Vec<Change>>> = Arc::default();
    let first = start(
        &local,
        &seen,
        &peer_at,
        &link_at,
        directory.path(),
        &memory,
        &processes,
    );
    want(&local, phase_of("m", Phase::Running)).await;
    first.stop.cancel();
    first.working.await.unwrap().unwrap();

    let (region, recorded) = {
        let module = memory.0.lock().unwrap();
        let (region, (_, own)) = module.regions.iter().next().expect("the machine's region");
        (region.clone(), own.clone())
    };
    let fresh = MemoryLayerName::from("lyr_cut_own");
    crate::memory::Memory::freeze(&memory, &region, &fresh).expect("the hold's freeze");
    let before_hold = (4 << 20, 4096);
    let written_since = (20 << 20, 4096);
    {
        let mut module = memory.0.lock().unwrap();
        module.layer_holds = [
            (recorded.clone(), vec![before_hold]),
            (fresh.clone(), vec![written_since]),
        ]
        .into();
        module.pending = vec![written_since];
    }

    let second = start(
        &local,
        &seen,
        &peer_at,
        &link_at,
        directory.path(),
        &memory,
        &processes,
    );
    // As the worker started again keeps it, before the move changes it.
    let held: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.path().join("held.json")).unwrap())
            .unwrap();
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
    let carried = |at: u64| {
        sent.lock().unwrap().iter().any(|chunk| {
            let len = match chunk.data.is_empty() {
                true => chunk.zeros,
                false => chunk.data.len() as u64,
            };
            match chunk.runs.is_empty() {
                true => chunk.at <= at && at < chunk.at + len,
                false => chunk
                    .runs
                    .iter()
                    .any(|run| run.at <= at && at < run.at + run.len),
            }
        })
    };
    assert!(
        carried(written_since.0),
        "a page the machine wrote into the own layer its record did not name reaches worker-1, though the rounds' first ask took its mark"
    );
    assert!(
        carried(before_hold.0),
        "a page of the layer frozen by the hold reaches worker-1"
    );

    let taken_up = &held["m"]["regions"][0];
    assert_eq!(
        taken_up["own"], fresh.0,
        "the region is taken up with the host module's own layer: {held}"
    );
    assert_eq!(
        taken_up["under"].as_array().and_then(|under| under.last()),
        Some(&serde_json::Value::from(recorded.0.clone())),
        "the own layer recorded is kept as frozen right under it: {held}"
    );
    let state = local.state();
    let point = state.machines[&MachineId::from("m")]
        .from
        .clone()
        .expect("the machine is carried on from the point its hold took");
    let layers: Vec<MemoryLayerName> = state.points[&point]
        .taken
        .clone()
        .expect("the point was taken")
        .memory
        .iter()
        .flat_map(|region| region.layers.clone())
        .collect();
    assert!(
        layers.contains(&recorded) && layers.contains(&fresh),
        "the point the hold takes after the restart, as a capture's or a hibernation's would, stands on the layer the cut hold froze and on the own layer it left: {layers:?}"
    );
    second.stop.cancel();
    second.working.await.unwrap().unwrap();
    stop.cancel();
    let _ = serving.await;
    let _ = peer_serving.await;
    answering.abort();
}
