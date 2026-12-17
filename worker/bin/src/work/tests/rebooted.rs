//! A host that started again: its machines come back from their disks, each
//! with its taps made and set up as on a first start, though the worker's
//! record of what it holds still lists them.

use super::*;

const ADDRESS: &str = "10.64.0.3";

/// One host's worker, started and started again over the same files,
/// cluster, storage server, vmms and memory.
struct Host {
    directory: tempfile::TempDir,
    local: Arc<Local>,
    processes: Arc<FakeProcesses>,
    memory: FakeMemory,
    serving: CancellationToken,
}

struct Working {
    stop: CancellationToken,
    working: tokio::task::JoinHandle<anyhow::Result<()>>,
}

impl Working {
    async fn end(self) {
        self.stop.cancel();
        self.working.await.unwrap().unwrap();
    }
}

impl Host {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let local = Arc::new(
            Local::open(
                "worker-0".into(),
                directory.path().join("record.json"),
                || State::new(64 * MIB, Vec::new()),
            )
            .unwrap(),
        );
        let serving = CancellationToken::new();
        let storage = FakeStorage {
            cluster: local.clone(),
            kept: Arc::default(),
            here: Arc::default(),
            lives: Arc::default(),
        };
        let (at, stop) = (directory.path().join("link.sock"), serving.clone());
        tokio::spawn(async move {
            virtax_program::serve_unix(
                tonic::transport::Server::builder().add_service(StorageLinkServer::new(storage)),
                &at,
                stop,
            )
            .await
        });
        Self {
            directory,
            local,
            processes: Arc::new(FakeProcesses::default()),
            memory: FakeMemory::default(),
            serving,
        }
    }

    fn work(&self, network: Option<Arc<Mutex<virtax_network::Network>>>) -> Working {
        let path = self.directory.path();
        let worker = Worker::new(Parts {
            cluster: self.local.clone(),
            link: Link::open(path.join("link.sock"), self.local.clone()),
            memory: Arc::new(self.memory.clone()),
            processes: self.processes.clone(),
            paths: Paths {
                vmm: "virtax-vmm".into(),
                vmms: path.join("vmm"),
                blocks: path.join("blocks.sock"),
                held: path.join("held.json"),
                taps: "vx".into(),
            },
            spare: 0,
            sockets: Sockets::default(),
            maker: None,
            network,
            nets: nets(),
        })
        .unwrap();
        let stop = CancellationToken::new();
        let working = tokio::spawn(worker.work(stop.clone()));
        Working { stop, working }
    }

    async fn create(&self) {
        want(
            &self.local,
            Want::Volume {
                volume: "m.root".into(),
                size: 64 * MIB,
                over: Vec::new(),
            },
        )
        .await;
        want(
            &self.local,
            Want::Create {
                machine: "m".into(),
                shape: Shape {
                    cpus: 1,
                    memory: 64 * MIB,
                    boot: "root".into(),
                    nets: eth0(ADDRESS),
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
        want(&self.local, phase_of("m", Phase::Running)).await;
    }

    /// Waits until a vmm here runs the machine.
    async fn runs(&self) {
        tokio::time::timeout(Duration::from_secs(20), async {
            while self.processes.ran() == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("a vmm here runs the machine");
    }

    /// What a host's restart leaves: no vmm, no tap and no region of
    /// memory, the worker's files as they were.
    fn restart(&self) {
        let ended: Vec<_> = std::mem::take(&mut *self.processes.running.lock().unwrap())
            .into_values()
            .collect();
        for (stop, _) in ended {
            stop.cancel();
        }
        for socket in std::fs::read_dir(self.directory.path().join("vmm"))
            .unwrap()
            .filter_map(Result::ok)
        {
            let _ = std::fs::remove_file(socket.path());
        }
        self.processes.taps.lock().unwrap().clear();
        self.memory.0.lock().unwrap().regions.clear();
    }

    fn end(&self) {
        self.serving.cancel();
    }
}

fn tap() -> String {
    crate::vmm::tap_name("vx", "m", "eth0")
}

/// After the host started again, the worker's record still lists the tap of
/// a machine it starts again from its disks: the tap is made again all the
/// same, as on its first start.
#[tokio::test]
async fn a_machine_started_again_after_its_host_restarted_has_its_tap_made_again() {
    let host = Host::new().await;
    let working = host.work(None);
    host.create().await;
    host.runs().await;
    assert!(host.processes.taps.lock().unwrap().contains(&tap()));
    working.end().await;

    host.restart();
    let working = host.work(None);
    host.runs().await;
    assert!(
        host.processes.taps.lock().unwrap().contains(&tap()),
        "the tap is made again"
    );
    working.end().await;
    host.end();
}

/// The regions held for the machine, as held.json records them.
fn regions_recorded(host: &Host) -> Vec<String> {
    let record: serde_json::Value = serde_json::from_slice(
        &std::fs::read(host.directory.path().join("held.json")).expect("held.json"),
    )
    .expect("held.json reads");
    record["m"]["regions"]
        .as_array()
        .expect("the machine's regions")
        .iter()
        .map(|region| region["name"].as_str().expect("a name").to_owned())
        .collect()
}

/// After the host started again, the machine started again from its disks
/// holds its new region alone: the one gone with the host is dropped from
/// the record, so that no later move reads its layers.
#[tokio::test]
async fn a_machine_started_again_after_its_host_restarted_holds_its_new_region_alone() {
    let host = Host::new().await;
    let working = host.work(None);
    host.create().await;
    host.runs().await;
    let before = regions_recorded(&host);
    assert_eq!(before.len(), 1, "one region on the first start");
    working.end().await;

    host.restart();
    let working = host.work(None);
    host.runs().await;
    working.end().await;
    let after = regions_recorded(&host);
    assert_eq!(after.len(), 1, "one region after the restart: {after:?}");
    assert_ne!(after, before, "the region is the new one");
    let listed: Vec<String> = host
        .memory
        .0
        .lock()
        .unwrap()
        .regions
        .keys()
        .map(ToString::to_string)
        .collect();
    assert_eq!(after, listed, "the region the host module has");
    host.end();
}

/// A worker that started again on a host that stayed up starts nothing for a
/// machine whose vmm runs on, and asks for no tap.
#[tokio::test]
async fn a_worker_started_again_on_a_host_that_stayed_up_makes_no_tap() {
    let host = Host::new().await;
    let working = host.work(None);
    host.create().await;
    host.runs().await;
    working.end().await;
    let made = host
        .processes
        .taps_made
        .load(std::sync::atomic::Ordering::Relaxed);

    let working = host.work(None);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(host.processes.count(), 1, "the machine's vmm alone");
    assert_eq!(
        host.processes
            .taps_made
            .load(std::sync::atomic::Ordering::Relaxed),
        made,
        "no tap is made"
    );
    working.end().await;
    host.end();
}

fn run(command: &str, arguments: &[&str]) {
    let status = std::process::Command::new(command)
        .args(arguments)
        .status()
        .expect("the command runs");
    assert!(status.success(), "{command} {arguments:?}");
}

fn open_network(pins: &std::path::Path) -> Arc<Mutex<virtax_network::Network>> {
    let network = virtax_network::Network::open(virtax_network::Settings {
        addresses: "10.64.0.0/16".parse().expect("a block"),
        gateway: std::net::Ipv4Addr::new(10, 64, 0, 1),
        this: std::net::Ipv4Addr::new(10, 50, 0, 1),
        mtu: 1450,
        name_servers: vec![std::net::Ipv4Addr::new(1, 1, 1, 1)],
        underlay: std::net::Ipv4Addr::new(10, 50, 0, 1),
        pins: pins.to_owned(),
        outside: None,
        edges: Vec::new(),
        answered_from: Vec::new(),
        largest_segments: Vec::new(),
        endpoint: None,
        single_node: None,
    })
    .expect("the network opens");
    Arc::new(Mutex::new(network))
}

/// Whether device `name` is there and up, in this thread's namespace (which
/// /sys does not follow).
fn up(name: &str) -> bool {
    std::process::Command::new("ip")
        .args(["-o", "link", "show", "dev", name])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|line| {
            let flags = line.split_once('<')?.1.split_once('>')?.0.to_owned();
            Some(flags.split(',').any(|flag| flag == "UP"))
        })
        .unwrap_or(false)
}

/// On a real network, in a namespace of its own: a machine started again
/// from its disks after its host restarted, its tap gone with the host and
/// still listed in the worker's record, has its tap made, up and carrying
/// its net, as on its first start; a vmm opening it by name would otherwise
/// make a bare one, down.
#[test]
#[ignore = "needs root: ./check runs it with sudo"]
fn as_root_a_machine_started_again_after_its_host_restarted_has_its_tap_up_on_a_real_network() {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                // SAFETY: unshare touches no memory; CLONE_NEWNET moves only this thread, and the threads it starts, to a network namespace of their own.
                let unshared = unsafe { libc::unshare(libc::CLONE_NEWNET) };
                assert_eq!(unshared, 0, "unshare: {}", std::io::Error::last_os_error());
                run("ip", &["link", "set", "lo", "up"]);
                let dummies = std::process::Command::new("ip")
                    .args(["link", "add", "vx-probe", "type", "dummy"])
                    .status()
                    .is_ok_and(|status| status.success());
                match dummies {
                    true => run("ip", &["link", "del", "vx-probe"]),
                    false => {
                        run(
                            "ip",
                            &[
                                "link",
                                "add",
                                "virtax-net0",
                                "type",
                                "veth",
                                "peer",
                                "name",
                                "virtax-net0p",
                            ],
                        );
                        run("ip", &["link", "set", "virtax-net0", "arp", "off"]);
                    }
                }
                let bpf = std::fs::read_to_string("/proc/mounts")
                    .unwrap()
                    .lines()
                    .any(|line| {
                        line.split_whitespace().nth(1) == Some("/sys/fs/bpf")
                            && line.contains(" bpf ")
                    });
                if !bpf {
                    run("mount", &["-t", "bpf", "bpf", "/sys/fs/bpf"]);
                }
                let pins = |boot: u32| {
                    std::path::PathBuf::from(format!(
                        "/sys/fs/bpf/virtax-worker-test-{}-{boot}",
                        std::process::id(),
                    ))
                };
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async {
                    let host = Host::new().await;
                    let network = open_network(&pins(1));
                    let working = host.work(Some(Arc::clone(&network)));
                    host.create().await;
                    host.runs().await;
                    assert!(up(&tap()), "the tap is up on the first start");
                    working.end().await;
                    drop(network);

                    host.restart();
                    run("ip", &["link", "del", &tap()]);
                    drop(std::fs::remove_dir_all(pins(1)));
                    let network = open_network(&pins(2));
                    let working = host.work(Some(Arc::clone(&network)));
                    host.runs().await;
                    assert!(up(&tap()), "the tap is there and up after the restart");
                    assert!(
                        pins(2).join("taps").join(tap()).exists(),
                        "the network set the tap up again: its program's link is pinned under the new pins"
                    );
                    working.end().await;
                    host.end();
                });
                drop(runtime);
                drop(std::fs::remove_dir_all(pins(2)));
            })
            .join()
            .expect("the test's thread");
    });
}
