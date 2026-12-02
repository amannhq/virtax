use super::*;

fn state_freezes(bench: &Bench, live: &str) {
    bench
        .local
        .change(|state| {
            state.apply(&Change::Frozen {
                volume: "m.root".into(),
                live: live.into(),
            })
        })
        .unwrap()
        .unwrap();
}

async fn until_freezes(bench: &Bench, count: usize) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while bench.here.lock().unwrap().freezes < count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the freeze the state names is ordered");
}

/// A worker that heard its storage server freeze a volume under one live
/// layer, while the state names another its storage server refuses, orders
/// the refused freeze once and not again on every change it hears.
#[tokio::test]
async fn a_freeze_the_storage_server_refused_is_not_ordered_again_for_the_same_live_layer() {
    let bench = Bench::new().await;
    bench.create("m", "10.64.0.3").await;
    want(&bench.local, phase_of("m", Phase::Running)).await;
    let before = bench.here.lock().unwrap().freezes;
    state_freezes(&bench, "m.root.heard");
    until_freezes(&bench, before + 1).await;

    bench.here.lock().unwrap().freezing_fails = true;
    state_freezes(&bench, "m.root.stale");
    tokio::time::timeout(Duration::from_secs(10), async {
        while bench.here.lock().unwrap().refused_freezes == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the freeze the state names is ordered");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        bench.here.lock().unwrap().refused_freezes,
        1,
        "a freeze the storage server refused is ordered once, not again and again"
    );
    bench.end().await;
}
