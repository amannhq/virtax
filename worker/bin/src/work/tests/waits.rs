use std::sync::atomic::AtomicUsize;

use super::*;

/// A stand-in cluster that counts the views of it made.
struct Viewed {
    local: Arc<Local>,
    views: AtomicUsize,
}

impl Cluster for Viewed {
    fn node(&self) -> &NodeName {
        self.local.node()
    }

    fn state(&self) -> Arc<State> {
        self.views.fetch_add(1, Ordering::SeqCst);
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
}

/// A wait for what the storage server says makes no view of the cluster,
/// however often the cluster changes meanwhile; a wait that looks at the
/// cluster makes one each time it wakes.
#[tokio::test]
async fn a_wait_for_what_the_storage_server_says_makes_no_view_of_the_cluster() {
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
    let here: Arc<Mutex<Here>> = Arc::default();
    let link_at = directory.path().join("link.sock");
    let serving = {
        let storage = FakeStorage {
            cluster: local.clone(),
            kept: Arc::default(),
            here: here.clone(),
            lives: Arc::default(),
        };
        let (at, stop) = (link_at.clone(), stop.clone());
        tokio::spawn(async move {
            virtax_program::serve_unix(
                tonic::transport::Server::builder().add_service(StorageLinkServer::new(storage)),
                &at,
                stop,
            )
            .await
        })
    };
    let viewed = Arc::new(Viewed {
        local: local.clone(),
        views: AtomicUsize::new(0),
    });
    let worker = Worker::new(Parts {
        cluster: viewed.clone(),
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
    let shared = Arc::clone(&worker.shared);
    let changing = |local: Arc<Local>, here: Arc<Mutex<Here>>| async move {
        for _ in 0..20 {
            local.change(|state| state.counter += 1).unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        here.lock().unwrap().dropping_slowly = false;
    };
    let volume = VolumeName::from("v");

    here.lock().unwrap().dropping_slowly = true;
    viewed.views.store(0, Ordering::SeqCst);
    let changes = tokio::spawn(changing(local.clone(), here.clone()));
    shared
        .drop_volumes(std::slice::from_ref(&volume))
        .await
        .expect("the volume is let go");
    changes.await.unwrap();
    assert_eq!(
        viewed.views.load(Ordering::SeqCst),
        0,
        "no view of the cluster is made while waiting for the storage server"
    );

    here.lock().unwrap().dropping_slowly = true;
    viewed.views.store(0, Ordering::SeqCst);
    let changes = tokio::spawn(changing(local.clone(), here.clone()));
    shared.parts.link.order(Order::Drop(volume.clone()));
    shared
        .until(
            Duration::from_secs(5),
            "the volume to be let go",
            |order| matches!(order, Order::Drop(dropped) if *dropped == volume),
            |_, heard| heard.dropped.contains(&volume),
        )
        .await
        .expect("the volume is let go");
    changes.await.unwrap();
    assert!(
        viewed.views.load(Ordering::SeqCst) >= 10,
        "a wait that looks at the cluster makes a view each time it changes: {}",
        viewed.views.load(Ordering::SeqCst)
    );

    stop.cancel();
    let _ = serving.await;
}
