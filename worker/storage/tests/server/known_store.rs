//! A storage server keeps an identity of its local store, and does not serve
//! a volume whose live layer, open on this worker, is in neither a store new
//! to it nor the pool.

use super::*;

/// The store's identity as kept in `local`.
fn store_of(local: &Path) -> (String, bool) {
    let kept: toml::Table = std::fs::read_to_string(local.join("store"))
        .expect("the store has an identity")
        .parse()
        .expect("the identity reads");
    (
        kept["id"].as_str().expect("an id").to_owned(),
        kept["fresh"].as_bool().expect("fresh or not"),
    )
}

/// The volume's record as `worker` answers it, open on no worker.
fn open_nowhere(to: answered::To) -> answered::To {
    match to {
        answered::To::Volume(mut answer) => {
            if let Some(volume) = answer.volume.as_mut() {
                volume.open = None;
            }
            answered::To::Volume(answer)
        }
        other => other,
    }
}

async fn start(local: &Path) -> Server {
    let module = FakeModule::default();
    Server::start_in(
        module.clone(),
        Arc::new(module),
        None,
        Some(local.to_path_buf()),
    )
    .await
}

/// Attaches `volume` as a vmm does, answering the volume's record with
/// `record`, and answers whether it is served.
async fn attach(
    server: &Server,
    worker: &mut FakeWorker,
    volume: &str,
    record: impl Fn(answered::To) -> answered::To,
) -> Result<(), tonic::Status> {
    let attaching = tokio::spawn({
        let mut storage = server.storage();
        let volume = volume.to_owned();
        async move {
            storage
                .attach(AttachRequest {
                    volume,
                    r#as: "data".to_owned(),
                })
                .await
        }
    });
    let asked = worker.asked().await;
    let to = record(worker.cluster.volume(volume, 1 << 20));
    worker.answer(asked.question, to);
    attaching.await.expect("the attach runs").map(|_| ())
}

/// The next tell of `volume` not served, past any other tell.
async fn told_behind(worker: &mut FakeWorker, volume: &str) -> virtax_storage::TellBehind {
    tokio::time::timeout(PATIENCE, async {
        loop {
            if let told::Told::Behind(behind) = worker.told().await
                && behind.volume == volume
            {
                return behind;
            }
        }
    })
    .await
    .expect("the worker is told the volume is not served")
}

/// A store emptied under a running machine, as a new disk or an emptied
/// directory leaves it, and the server started again: the volume the record
/// has open here is in neither the store nor the pool, and is refused,
/// never opened empty, on this start and on the next, before and after a
/// worker knows the store, until the volume is dropped.
#[tokio::test]
async fn a_volume_open_here_in_neither_a_new_store_nor_the_pool_is_refused_until_dropped() {
    let directory = tempfile::tempdir().unwrap();
    let local = directory.path().join("local");
    let server = start(&local).await;
    let (store, fresh) = store_of(&local);
    assert!(fresh, "a store made in an empty place is new");
    let mut worker = server.talk().await;
    let refused = attach(&server, &mut worker, "disk-behind", |to| to)
        .await
        .expect_err("the volume is not served");
    assert_eq!(refused.code(), tonic::Code::Unavailable, "{refused:?}");
    let behind = told_behind(&mut worker, "disk-behind").await;
    assert_eq!(behind.live, "disk-behind-live");
    drop(worker);
    server.stop().await;

    let server = start(&local).await;
    assert_eq!(
        store_of(&local),
        (store.clone(), true),
        "the same store, still new"
    );
    let mut worker = server.talk().await;
    told_behind(&mut worker, "disk-behind").await;
    worker.order(ordered::Order::Warm(virtax_storage::OrderWarm {
        volume: "disk-behind".to_owned(),
        ..Default::default()
    }));
    worker.answer_volume("disk-behind", 1 << 20).await;
    let failed = tokio::time::timeout(PATIENCE, async {
        loop {
            if let told::Told::Failed(failed) = worker.told().await {
                return failed;
            }
        }
    })
    .await
    .expect("the warm fails");
    assert!(failed.why.contains("disk-behind-live"), "{}", failed.why);
    worker.order(ordered::Order::KnownStore(
        virtax_storage::OrderKnownStore {
            store: store.clone(),
            volumes: Vec::new(),
        },
    ));
    tokio::time::timeout(PATIENCE, async {
        while store_of(&local).1 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a worker that knows the store makes it no longer new");
    drop(worker);
    server.stop().await;

    let server = start(&local).await;
    let mut worker = server.talk().await;
    told_behind(&mut worker, "disk-behind").await;
    attach(&server, &mut worker, "disk-behind", |to| to)
        .await
        .expect_err("still refused once the store is known");
    worker.order(ordered::Order::Drop(virtax_storage::OrderDrop {
        volume: "disk-behind".to_owned(),
    }));
    worker.answer_volume("disk-behind", 1 << 20).await;
    tokio::time::timeout(PATIENCE, async {
        loop {
            if let told::Told::Dropped(dropped) = worker.told().await
                && dropped.volume == "disk-behind"
            {
                return;
            }
        }
    })
    .await
    .expect("the volume is dropped");
    attach(&server, &mut worker, "disk-behind", open_nowhere)
        .await
        .expect("a volume dropped is served anew");
    drop(worker);
    server.stop().await;
}

/// A store new to the server on a worker where the record has nothing open
/// (one that just joined, or a place the installer made): what a machine
/// starts there is served, and nothing is refused.
#[tokio::test]
async fn a_new_store_where_nothing_is_open_refuses_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let local = directory.path().join("local");
    std::fs::create_dir_all(&local).unwrap();
    let server = start(&local).await;
    assert!(store_of(&local).1);
    let mut worker = server.talk().await;
    attach(&server, &mut worker, "disk-new", open_nowhere)
        .await
        .expect("a volume open nowhere is served from a new store");
    drop(worker);
    server.stop().await;
}

/// A store a build before kept, with its layers and no identity: it is the
/// store the server had, never new, and a volume open here whose live layer
/// it holds is served as before.
#[tokio::test]
async fn a_store_kept_by_a_build_before_is_adopted_and_refuses_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let local = directory.path().join("local");
    let server = start(&local).await;
    let mut worker = server.talk().await;
    worker.order(ordered::Order::KnownStore(
        virtax_storage::OrderKnownStore {
            store: store_of(&local).0,
            volumes: Vec::new(),
        },
    ));
    attach(&server, &mut worker, "disk-kept", open_nowhere)
        .await
        .expect("served");
    drop(worker);
    server.stop().await;
    std::fs::remove_file(local.join("store")).unwrap();
    assert!(local.join("layers").exists());

    let server = start(&local).await;
    assert!(
        !store_of(&local).1,
        "a store with layers and no identity is adopted"
    );
    let mut worker = server.talk().await;
    attach(&server, &mut worker, "disk-kept", |to| to)
        .await
        .expect("a volume open here whose layer the adopted store holds is served");
    drop(worker);
    server.stop().await;
}

/// A store moved whole to another place keeps its identity, and is the same
/// store: nothing is refused.
#[tokio::test]
async fn a_store_moved_whole_is_the_same_store() {
    let directory = tempfile::tempdir().unwrap();
    let (local, moved) = (
        directory.path().join("local"),
        directory.path().join("moved"),
    );
    let server = start(&local).await;
    let (store, _) = store_of(&local);
    let mut worker = server.talk().await;
    worker.order(ordered::Order::KnownStore(
        virtax_storage::OrderKnownStore {
            store: store.clone(),
            volumes: Vec::new(),
        },
    ));
    attach(&server, &mut worker, "disk-moved", open_nowhere)
        .await
        .expect("served");
    drop(worker);
    server.stop().await;
    std::fs::rename(&local, &moved).unwrap();

    let server = start(&moved).await;
    assert_eq!(store_of(&moved), (store, false));
    let mut worker = server.talk().await;
    attach(&server, &mut worker, "disk-moved", |to| to)
        .await
        .expect("the same store serves the volume open here");
    drop(worker);
    server.stop().await;
}

/// The store of a running machine as the build before keeps it, by that
/// build's own storage server (`VIRTAX_TRY_BEFORE_WORKER`, that build's
/// worker program), and this build started on it as a roll does: the store
/// is adopted, never new, and the volume open here is served.
#[tokio::test]
#[ignore = "runs the storage server of the build before: needs VIRTAX_TRY_BEFORE_WORKER (its worker program)"]
async fn a_store_the_build_before_wrote_is_adopted_and_its_volume_served() {
    let Ok(before) = std::env::var("VIRTAX_TRY_BEFORE_WORKER") else {
        println!("virtax-try: VIRTAX_TRY_BEFORE_WORKER is not given: nothing is tried");
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let local = directory.path().join("local");
    let config = directory.path().join("storage.toml");
    std::fs::write(
        &config,
        format!(
            "node = \"worker-test\"\nlocal = \"{}\"\nqueues = 2\npush_before_stop_seconds = 1\n\n[pools.scratch]\nfile = \"{}\"\nsize = {POOL}\n",
            local.display(),
            directory.path().join("pool").display(),
        ),
    )
    .unwrap();
    let (blocks, link) = (
        directory.path().join("before-blocks.sock"),
        directory.path().join("before-link.sock"),
    );
    let mut server = std::process::Command::new(&before)
        .arg("storage")
        .arg("--config")
        .arg(&config)
        .arg("--blocks")
        .arg(&blocks)
        .arg("--link")
        .arg(&link)
        .spawn()
        .expect("the build before's storage server starts");
    tokio::time::timeout(PATIENCE, async {
        while !link.exists() || !blocks.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the build before's storage server listens");
    let mut worker = FakeWorker::open(&link).await;
    worker.order(ordered::Order::Warm(virtax_storage::OrderWarm {
        volume: "disk-before".to_owned(),
        ..Default::default()
    }));
    worker.answer_volume("disk-before", 1 << 20).await;
    tokio::time::timeout(PATIENCE, async {
        loop {
            if let told::Told::Warm(warm) = worker.told().await
                && warm.volume == "disk-before"
            {
                return;
            }
        }
    })
    .await
    .expect("the build before warms the volume");
    drop(worker);
    // SAFETY: the pid is of the child this test started and has not waited for.
    let ended = unsafe { libc::kill(i32::try_from(server.id()).unwrap(), libc::SIGTERM) };
    assert_eq!(
        ended, 0,
        "the build before's storage server is told to stop"
    );
    server.wait().unwrap();
    assert!(
        !local.join("store").exists(),
        "the build before names no store"
    );
    assert!(local.join("layers").exists());

    let module = FakeModule::default();
    let server = Server::start_in(
        module.clone(),
        Arc::new(module),
        Some(format!(
            "[pools.scratch]\nfile = \"{}\"\nsize = {POOL}\n",
            directory.path().join("pool").display()
        )),
        Some(local.clone()),
    )
    .await;
    assert!(
        !store_of(&local).1,
        "the store the build before kept is adopted, not new"
    );
    let mut worker = server.talk().await;
    attach(&server, &mut worker, "disk-before", |to| to)
        .await
        .expect("the volume open here is served from the adopted store");
    drop(worker);
    server.stop().await;
}
