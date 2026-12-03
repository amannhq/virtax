use super::*;

fn open_on(to: answered::To, node: &str) -> answered::To {
    match to {
        answered::To::Volume(mut answer) => {
            if let Some(volume) = answer.volume.as_mut() {
                volume.open = Some(node.to_owned());
            }
            answered::To::Volume(answer)
        }
        other => other,
    }
}

#[tokio::test]
async fn a_volume_the_cluster_has_open_on_another_worker_is_not_served_to_a_vmm_that_attaches() {
    let server = Server::start().await;
    let mut worker = server.talk().await;
    let attaching = tokio::spawn({
        let mut storage = server.storage();
        async move {
            storage
                .attach(AttachRequest {
                    volume: "disk-elsewhere".to_owned(),
                    r#as: "data".to_owned(),
                })
                .await
        }
    });
    let asked = worker.asked().await;
    let to = open_on(
        worker.cluster.volume("disk-elsewhere", 1 << 20),
        "worker-other",
    );
    worker.answer(asked.question, to);
    let refused = attaching.await.unwrap().unwrap_err();
    assert_eq!(refused.code(), tonic::Code::Unavailable, "{refused:?}");
    let detail: virtax_storage::CannotServe =
        virtax_program::failure_detail(&refused, "virtax.storage.CannotServe").unwrap();
    assert_eq!(detail.volume, "disk-elsewhere");
    let socket = virtax_storage::vhost_socket(&server.blocks(), &"disk-elsewhere".into());
    assert!(!socket.exists(), "nothing is served for it");
    drop(worker);
    server.stop().await;
}

#[tokio::test]
async fn a_vmm_that_attaches_again_after_a_drop_that_was_called_off_is_served_at_once() {
    let server = Server::start().await;
    let mut worker = server.talk().await;
    worker.order(ordered::Order::Warm(virtax_storage::OrderWarm {
        volume: "disk-back".to_owned(),
    }));
    worker.answer_volume("disk-back", 1 << 20).await;
    assert!(matches!(worker.told().await, told::Told::Warm(_)));
    let attach = || {
        let mut storage = server.storage();
        async move {
            storage
                .attach(AttachRequest {
                    volume: "disk-back".to_owned(),
                    r#as: "data".to_owned(),
                })
                .await
        }
    };
    attach().await.expect("the first attach is served");
    let socket = virtax_storage::vhost_socket(&server.blocks(), &"disk-back".into());
    assert!(socket.exists());

    worker.order(ordered::Order::Drop(virtax_storage::OrderDrop {
        volume: "disk-back".to_owned(),
    }));
    assert!(matches!(worker.told().await, told::Told::Dropped(_)));
    assert!(!socket.exists(), "a drop ends what was served");

    worker.order(ordered::Order::Warm(virtax_storage::OrderWarm {
        volume: "disk-back".to_owned(),
    }));
    worker.answer_volume("disk-back", 1 << 20).await;
    assert!(matches!(worker.told().await, told::Told::Warm(_)));
    let again = tokio::time::timeout(Duration::from_secs(5), attach())
        .await
        .expect("the attach is answered at once, with no question to the worker");
    again.expect("the same vmm attaches again and is served");
    assert!(
        socket.exists(),
        "the volume is served again at the same place"
    );
    drop(worker);
    server.stop().await;
}

/// A detach that names an earlier attachment of the volume, arriving after
/// the same vmm let go and attached it again, lets go of nothing and says
/// it was superseded; one that names the current attachment, or none, lets
/// it go.
#[tokio::test]
async fn a_late_detach_of_an_earlier_attachment_lets_go_of_no_later_one() {
    let server = Server::start().await;
    let mut worker = server.talk().await;
    worker.order(ordered::Order::Warm(virtax_storage::OrderWarm {
        volume: "disk-twice".to_owned(),
    }));
    worker.answer_volume("disk-twice", 1 << 20).await;
    assert!(matches!(worker.told().await, told::Told::Warm(_)));
    let mut storage = server.storage();
    let attach = |storage: &mut StorageClient<Channel>| {
        let mut storage = storage.clone();
        async move {
            storage
                .attach(AttachRequest {
                    volume: "disk-twice".to_owned(),
                    r#as: "data".to_owned(),
                })
                .await
                .expect("served")
                .into_inner()
                .attachment
        }
    };
    let detach = |storage: &mut StorageClient<Channel>, attachment: u64| {
        let mut storage = storage.clone();
        async move {
            storage
                .detach(DetachRequest {
                    volume: "disk-twice".to_owned(),
                    attachment,
                })
                .await
        }
    };
    let first = attach(&mut storage).await;
    assert_ne!(first, 0, "an attachment is never numbered 0");
    assert_eq!(
        attach(&mut storage).await,
        first,
        "the same vmm attached already"
    );
    let socket = virtax_storage::vhost_socket(&server.blocks(), &"disk-twice".into());
    assert!(
        !detach(&mut storage, first)
            .await
            .unwrap()
            .into_inner()
            .superseded
    );
    assert!(!socket.exists());
    let second = attach(&mut storage).await;
    assert!(second > first, "{second} after {first}");
    let late = detach(&mut storage, first).await.unwrap().into_inner();
    assert!(
        late.superseded,
        "the late detach names an attachment that is gone"
    );
    assert!(socket.exists(), "the later attachment is still served");
    assert!(
        !detach(&mut storage, 0)
            .await
            .unwrap()
            .into_inner()
            .superseded
    );
    assert!(!socket.exists(), "0 lets go of the current attachment");
    drop(worker);
    server.stop().await;
}
