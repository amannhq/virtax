use super::*;

const PAGE: u64 = 4096;

fn chunk(attempt: &str, round: u32, page: u64, byte: u8) -> crate::proto::PageChunk {
    crate::proto::PageChunk {
        machine: "m".into(),
        attempt: attempt.into(),
        round,
        at: page * PAGE,
        data: vec![byte; PAGE as usize].into(),
        ..Default::default()
    }
}

fn expect(attempt: &str) -> crate::proto::ExpectRequest {
    crate::proto::ExpectRequest {
        attempt: attempt.into(),
        machine: "m".into(),
        from: "worker-0".into(),
        built: None,
    }
}

fn left_over_file(coming: &Coming) -> std::path::PathBuf {
    coming._directory.path().join("left-over.json")
}

/// Has the worker make a pass now, as any change it sees does.
fn poke(coming: &Coming) {
    coming
        .local
        .change(|state| {
            if let Some(m) = state.machines.get_mut(&MachineId::from("m")) {
                m.gently = Some(m.gently.map_or(Duration::from_millis(1), |gently| {
                    gently + Duration::from_millis(1)
                }));
            }
        })
        .unwrap();
}

/// A region still written into when its attempt is called off is left over,
/// kept in a file beside what the worker holds, and removed as soon as
/// nothing maps it, with no next attempt of the machine coming.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_region_left_over_is_kept_and_removed_once_nothing_maps_it_with_no_next_attempt() {
    let mut coming = coming().await;
    coming
        .client
        .expect(expect("first"))
        .await
        .expect("expected");
    let gate: crate::work::tests::Gate =
        Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    {
        let mut module = coming.memory.0.lock().unwrap();
        module.gated_write = Some((60 * PAGE, Arc::clone(&gate)));
        let closed = Arc::clone(&gate);
        module.in_use = Some(Arc::new(move || !*closed.0.lock().unwrap()));
    }
    let (chunks, stream) = tokio::sync::mpsc::channel(4);
    let mut call = coming.client.clone();
    let held = tokio::spawn(async move {
        call.pages(tokio_stream::wrappers::ReceiverStream::new(stream))
            .await
    });
    chunks.send(chunk("first", 0, 60, 0x61)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let _ = tokio::time::timeout(
        crate::work::laying::LAY_BOUND + Duration::from_secs(3),
        coming.client.forget(crate::proto::ForgetRequest {
            attempt: "first".into(),
            machine: "m".into(),
            from: "worker-0".into(),
        }),
    )
    .await
    .expect("the call-off is answered within the bound");
    let kept: crate::work::left_over::LeftOvers = serde_json::from_slice(
        &std::fs::read(left_over_file(&coming)).expect("the file of what is left over"),
    )
    .expect("it reads");
    let region = kept[&MachineId::from("m")][0].region.clone();
    assert!(
        coming
            .memory
            .0
            .lock()
            .unwrap()
            .regions
            .contains_key(&region)
    );
    {
        let (open, opened) = &*gate;
        *open.lock().unwrap() = true;
        opened.notify_all();
    }
    drop(chunks);
    let _ = tokio::time::timeout(Duration::from_secs(5), held).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    while coming
        .memory
        .0
        .lock()
        .unwrap()
        .regions
        .contains_key(&region)
    {
        assert!(
            Instant::now() < deadline,
            "the region left over is removed once nothing maps it"
        );
        poke(&coming);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !left_over_file(&coming).exists(),
        "nothing is kept as left over any more"
    );
    coming.end().await;
}

/// What is left over is read back from its file, as a worker started again
/// reads it.
#[test]
fn what_is_left_over_is_read_back_from_its_file() {
    let directory = tempfile::tempdir().unwrap();
    let held = directory.path().join("held.json");
    let path = crate::work::left_over::path(&held);
    assert_eq!(path, directory.path().join("left-over.json"));
    assert!(crate::work::left_over::load(&path).is_empty());
    let mut left = crate::work::left_over::LeftOvers::new();
    left.entry(MachineId::from("m"))
        .or_default()
        .push(crate::work::left_over::LeftOver {
            region: RegionName::from("region-7"),
            own: MemoryLayerName::from("m.own"),
        });
    std::fs::write(&path, serde_json::to_vec(&left).unwrap()).unwrap();
    assert_eq!(crate::work::left_over::load(&path), left);
    std::fs::write(&path, b"not json").unwrap();
    assert!(
        crate::work::left_over::load(&path).is_empty(),
        "a file that cannot be read is said and taken as nothing"
    );
}

/// A machine's move forgotten here keeps no attempt of it.
#[tokio::test]
async fn a_forgotten_move_keeps_no_attempt() {
    let mut coming = coming().await;
    coming
        .client
        .expect(expect("first"))
        .await
        .expect("expected");
    assert!(lock(&coming.shared.attempts).contains_key(&MachineId::from("m")));
    coming
        .client
        .forget(crate::proto::ForgetRequest {
            attempt: "first".into(),
            machine: "m".into(),
            from: "worker-0".into(),
        })
        .await
        .expect("forgotten");
    assert!(
        !lock(&coming.shared.attempts).contains_key(&MachineId::from("m")),
        "no attempt is kept for a machine nothing expects"
    );
    coming
        .client
        .expect(expect("second"))
        .await
        .expect("expected again");
    coming
        .client
        .pages(tokio_stream::iter(vec![chunk("first", 0, 3, 0x31)]))
        .await
        .expect_err("a call of the forgotten attempt lays nothing");
    coming
        .client
        .pages(tokio_stream::iter(vec![chunk("second", 0, 3, 0x32)]))
        .await
        .expect("the attempt expected now is laid");
    coming.end().await;
}

/// One machine's pages waiting for a layer of its memory to come from the
/// pool hold up no other machine's pages into this worker.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_machines_receive_waiting_holds_up_no_other_machines_pages() {
    let mut coming = coming_shaped(None, |state| {
        let mut other = state.machines[&MachineId::from("m")].clone();
        other.disks = Vec::new();
        other.regions = vec![Region {
            at: 0,
            size: 64 * MIB,
            layers: vec!["o.under".into(), "o.own".into()],
        }];
        state.machines.insert(MachineId::from("o"), other);
    })
    .await;
    coming
        .client
        .expect(crate::proto::ExpectRequest {
            attempt: "o1".into(),
            machine: "o".into(),
            from: "worker-0".into(),
            built: None,
        })
        .await
        .expect("the other machine is expected");
    let mut call = coming.client.clone();
    let waiting = tokio::spawn(async move {
        call.pages(tokio_stream::iter(vec![crate::proto::PageChunk {
            machine: "o".into(),
            attempt: "o1".into(),
            round: 0,
            at: 0,
            data: vec![0x0f; PAGE as usize].into(),
            ..Default::default()
        }]))
        .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !waiting.is_finished(),
        "the other machine's receive waits for its layer"
    );
    let started = Instant::now();
    tokio::time::timeout(Duration::from_secs(5), coming.sent())
        .await
        .expect("this machine's pages and last are taken while the other one's receive waits");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "not held up: {:?}",
        started.elapsed()
    );
    coming
        .memory
        .0
        .lock()
        .unwrap()
        .layers
        .insert(MemoryLayerName::from("o.under"));
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("the other machine's pages are taken once its layer is here")
        .unwrap()
        .expect("held");
    coming.end().await;
}

/// A disk let go for a switch, told with the places its live layer holds, is
/// followed at once up to where it was let go, however far the other
/// worker's view of the cluster is ahead of this one's: the places carried
/// stand in for the view.
#[tokio::test]
async fn a_disk_let_go_with_its_places_is_followed_at_once_whatever_this_workers_view() {
    let mut coming = coming().await;
    let ahead = coming.local.position() + 1_000_000;
    let asked = std::time::Instant::now();
    let answer = tokio::time::timeout(
        Duration::from_secs(1),
        coming.client.pushed(crate::proto::PushedRequest {
            machine: "m".into(),
            volume: "m.root".into(),
            through: 4 * PAGE,
            at: ahead,
            left: Some(crate::proto::DiskLeft {
                live: "m.root.live".into(),
                sequence: 0,
                newest_slot: None,
                newest_at: None,
                held: vec![crate::proto::HeldPlace {
                    pool: "storage-1".into(),
                    at: 0,
                }],
            }),
        }),
    )
    .await
    .expect("answered before this worker's view could reach the other's")
    .expect("followed")
    .into_inner();
    assert_eq!(answer.followed, 4 * PAGE);
    assert!(asked.elapsed() < Duration::from_secs(1));
    coming.stop.cancel();
    coming.working.await.unwrap().unwrap();
}
