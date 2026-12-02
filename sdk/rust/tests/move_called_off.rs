#![allow(clippy::unwrap_used, clippy::expect_used)]

mod fake;

use std::time::Duration;

use fake::{Behaviour, Fake};
use virtax::{Arrival, Doing};
use virtax_client::api::cluster as c;
use virtax_cluster_proto as cluster;
use virtax_machine::proto as model;

const WHY: &str = "worker-1 did not take the machine within 0.05 s; it runs on here, and the move can be tried again";

#[tokio::test]
async fn a_move_called_off_at_its_bound_ends_the_wait_with_the_workers_words_even_when_only_a_change_tells_of_it()
 {
    let (fake, client) = Fake::start().await;
    let mut placed = fake::placed("mch_1", model::Phase::Running);
    placed.on = Some("worker-0".into());
    fake.state.put(placed);
    fake.behave(Behaviour {
        quiet: true,
        ..Behaviour::default()
    });
    let waiting = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .machine("mch_1")
                .move_()
                .to("worker-1")
                .held_still_at_most(Duration::from_millis(50))
                .wait()
                .await
        }
    });
    while !fake.methods().iter().any(|method| method == "Machine.Move") {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut stayed = fake.state.machine("mch_1").unwrap();
    assert_eq!(stayed.moving.as_deref(), Some("worker-1"));
    stayed.moving = None;
    stayed.called_off = Some(cluster::LastCalledOff {
        doing: cluster::Doing::Move.into(),
        why: WHY.into(),
        at: None,
    });
    fake.state.put(stayed);
    fake.state.emit(c::event::What::Changed(c::Changed {
        of: c::changed::Of::Machine.into(),
        id: "mch_1".into(),
        gone: false,
    }));
    let arrival = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("the wait ends")
        .unwrap()
        .unwrap();
    match arrival {
        Arrival::CalledOff {
            machine,
            doing: Doing::Move,
            why,
        } => {
            assert_eq!(why, WHY);
            assert_eq!(machine.on.map(String::from).as_deref(), Some("worker-0"));
        }
        other => panic!("the move ended as {other:?}"),
    }
}
