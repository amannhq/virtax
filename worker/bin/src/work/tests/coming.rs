use super::*;

/// A worker with no work running, its storage server a fake that records
/// each order it is given, so that a test drives the worker's shared part
/// alone.
struct Idle {
    shared: Arc<Shared<Local, FakeProcesses>>,
    here: Arc<Mutex<Here>>,
    stop: CancellationToken,
    _directory: tempfile::TempDir,
}

impl Idle {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let local = Arc::new(
            Local::open(
                "worker-1".into(),
                directory.path().join("record.json"),
                || State::new(64 * MIB, Vec::new()),
            )
            .unwrap(),
        );
        let stop = CancellationToken::new();
        let here: Arc<Mutex<Here>> = Arc::default();
        let link_at = directory.path().join("link.sock");
        let storage = FakeStorage {
            cluster: local.clone(),
            kept: Arc::default(),
            here: here.clone(),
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
            memory: Arc::new(FakeMemory::default()),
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
        Self {
            shared: Arc::clone(&worker.shared),
            here,
            stop,
            _directory: directory,
        }
    }

    /// Follows `volume` for machine `m` coming here, and waits until the
    /// storage server said it follows it.
    async fn followed(&self, volume: &VolumeName) {
        self.shared
            .follow_disks(&MachineId::from("m"), std::slice::from_ref(volume));
        self.shared
            .until_heard(
                Duration::from_secs(10),
                "the disk to be followed",
                |order| matches!(order, Order::Follow { volume: ordered, .. } if ordered == volume),
                |heard| heard.followed.contains_key(volume),
            )
            .await
            .expect("the disk is followed");
    }

    /// The orders given of `volume`, in order.
    fn orders_of(&self, volume: &VolumeName) -> Vec<&'static str> {
        self.here
            .lock()
            .unwrap()
            .disks
            .iter()
            .filter(|(_, of)| *of == volume.0)
            .map(|(what, _)| *what)
            .collect()
    }

    /// Ends stray follows on another thread, as often as it can, until the
    /// returned guard is dropped.
    fn sweeping(&self) -> Sweeping {
        let (shared, done) = (
            Arc::clone(&self.shared),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        let ended = Arc::clone(&done);
        let thread = std::thread::spawn(move || {
            while !ended.load(std::sync::atomic::Ordering::Relaxed) {
                shared.unfollow_not_coming();
            }
        });
        Sweeping {
            done,
            thread: Some(thread),
        }
    }
}

struct Sweeping {
    done: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Sweeping {
    fn drop(&mut self) {
        self.done.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

const TRIES: usize = 200;

/// A disk followed for a machine coming here and taken over once the switch
/// is agreed never has the pass that ends stray follows order its Unfollow
/// ahead of the TakeOver: the storage server would no longer follow it, and
/// the take-over, and the switch, would fail.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_unfollow_comes_between_a_coming_disks_follow_and_its_take_over() {
    let idle = Idle::new();
    let _sweeping = idle.sweeping();
    for at in 0..TRIES {
        let volume = VolumeName::from(format!("v{at}").as_str());
        idle.followed(&volume).await;
        if let Some(disk) = lock(&idle.shared.coming_disks).get_mut(&volume) {
            disk.left = Some(crate::work::disks::Left {
                live: LayerName::from(format!("v{at}.1").as_str()),
                end: 4096,
                sequence: 1,
                newest: None,
            });
        }
        idle.shared
            .take_over_disks(std::slice::from_ref(&volume))
            .await
            .expect("the disk is taken over");
        let orders = idle.orders_of(&volume);
        let taken = orders
            .iter()
            .position(|what| *what == "take over")
            .expect("the take-over is ordered");
        assert!(
            !orders[..taken].contains(&"unfollow"),
            "try {at}: nothing stops following the disk before its take-over: {orders:?}"
        );
    }
    idle.stop.cancel();
}

/// The same of a disk followed for a machine coming here that is warmed
/// instead: an Unfollow ahead of the warm would give up its frozen layers,
/// only for the warm to fetch them again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_unfollow_comes_between_a_coming_disks_follow_and_its_warm() {
    let idle = Idle::new();
    let _sweeping = idle.sweeping();
    for at in 0..TRIES {
        let volume = VolumeName::from(format!("v{at}").as_str());
        idle.followed(&volume).await;
        idle.shared
            .warm_as(
                &MachineId::from("m"),
                &[Disk {
                    name: "root".into(),
                    volume: volume.clone(),
                }],
                true,
            )
            .await
            .expect("the disk is warmed");
        let here = idle.here.lock().unwrap();
        assert!(
            here.warmed.contains(&volume.0),
            "try {at}: the disk is warmed"
        );
        assert!(
            !here.warmed_unfollowed.contains(&volume.0),
            "try {at}: nothing stops following the disk before its warm"
        );
    }
    idle.stop.cancel();
}
