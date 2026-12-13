use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::Output;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use tokio::net::TcpListener;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::codegen::BoxStream;
use tonic::transport::Server;
use tonic::{Request, Response, Status};
use virtax_cluster::proto as cluster;
use virtax_control_api::{cluster as clusters, machine};
use virtax_machine::proto as model;

static NEXT: AtomicU8 = AtomicU8::new(1);

const WHY: &str = "worker-1 did not take the machine within 0.05 s; it runs on here, and the move can be tried again";

#[derive(Clone, Default)]
struct Fake {
    me: String,
    reads: Arc<AtomicUsize>,
    /// After the first read, the machine is back on worker-0, paused, with
    /// no move under way and no call-off said, as a source that resumed it
    /// in place and could not resume it leaves it.
    paused_on_source: bool,
}

fn placed(moving: bool) -> cluster::Placed {
    cluster::Placed {
        id: "mch_1".into(),
        phase: model::Phase::Running.into(),
        wanted: model::Phase::Running.into(),
        on: Some("worker-0".into()),
        moving: moving.then(|| "worker-1".into()),
        called_off: (!moving).then(|| cluster::LastCalledOff {
            doing: cluster::Doing::Move.into(),
            why: WHY.into(),
            at: None,
        }),
        ..Default::default()
    }
}

#[tonic::async_trait]
impl clusters::cluster_server::Cluster for Fake {
    async fn leadership(
        &self,
        _: Request<clusters::LeadershipRequest>,
    ) -> Result<Response<BoxStream<clusters::LeadershipAnswer>>, Status> {
        let answer = clusters::LeadershipAnswer {
            leader: Some(cluster::Control {
                name: "control-1".into(),
                at: self.me.clone(),
                ..Default::default()
            }),
        };
        let leaders = tokio_stream::iter([Ok(answer)]).chain(tokio_stream::pending());
        Ok(Response::new(Box::pin(leaders)))
    }

    async fn events(
        &self,
        _: Request<clusters::EventsRequest>,
    ) -> Result<Response<BoxStream<clusters::Event>>, Status> {
        let reads = self.reads.clone();
        let changed = async_stream_once(reads);
        Ok(Response::new(Box::pin(
            changed.chain(tokio_stream::pending()),
        )))
    }
}

fn async_stream_once(
    reads: Arc<AtomicUsize>,
) -> impl tokio_stream::Stream<Item = Result<clusters::Event, Status>> {
    tokio_stream::once(()).then(move |()| {
        let reads = reads.clone();
        async move {
            while reads.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            Ok(clusters::Event {
                at: 7,
                time: None,
                what: Some(clusters::event::What::Changed(clusters::Changed {
                    of: clusters::changed::Of::Machine.into(),
                    id: "mch_1".into(),
                    gone: false,
                })),
            })
        }
    })
}

#[tonic::async_trait]
impl machine::machine_server::Machine for Fake {
    async fn r#move(
        &self,
        _: Request<machine::MoveRequest>,
    ) -> Result<Response<cluster::Placed>, Status> {
        Ok(Response::new(placed(true)))
    }

    async fn get(
        &self,
        _: Request<machine::GetRequest>,
    ) -> Result<Response<cluster::Placed>, Status> {
        let read = self.reads.fetch_add(1, Ordering::SeqCst);
        if self.paused_on_source && read > 0 {
            return Ok(Response::new(cluster::Placed {
                phase: model::Phase::Paused.into(),
                moving: None,
                called_off: None,
                ..placed(true)
            }));
        }
        Ok(Response::new(placed(read == 0)))
    }
}

async fn serve() -> Fake {
    serve_as(false).await
}

async fn serve_as(paused_on_source: bool) -> Fake {
    let at = IpAddr::V4(Ipv4Addr::new(
        127,
        75,
        0,
        NEXT.fetch_add(1, Ordering::Relaxed),
    ));
    let listener = TcpListener::bind(SocketAddr::new(at, virtax_control_api::PORT))
        .await
        .expect("the fake API binds");
    let fake = Fake {
        me: at.to_string(),
        paused_on_source,
        ..Fake::default()
    };
    tokio::spawn(
        Server::builder()
            .add_service(clusters::cluster_server::ClusterServer::new(fake.clone()))
            .add_service(machine::machine_server::MachineServer::new(fake.clone()))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    fake
}

async fn vx(fake: &Fake, words: &[&str]) -> Output {
    let home =
        std::env::temp_dir().join(format!("vx-called-off-{}-{}", fake.me, std::process::id()));
    tokio::process::Command::new(env!("CARGO_BIN_EXE_vx"))
        .args(words)
        .env("VIRTAX_API", &fake.me)
        .env("VIRTAX_API_KEY", "vxk_test")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("NO_COLOR", "1")
        .output()
        .await
        .expect("vx runs")
}

#[tokio::test]
async fn a_waited_move_called_off_at_its_bound_fails_with_the_workers_words() {
    let fake = serve().await;
    let output = vx(
        &fake,
        &[
            "machine",
            "move",
            "mch_1",
            "--to",
            "worker-1",
            "--held-still-at-most",
            "50ms",
            "--wait",
        ],
    )
    .await;
    let printed = String::from_utf8_lossy(&output.stdout);
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(4), "out: {printed}\nerr: {said}");
    assert!(!printed.contains("is on worker-0"), "{printed}");
    assert!(said.contains("the operation was called off"), "{said}");
    assert!(said.contains(WHY), "{said}");
    assert!(said.contains("move"), "{said}");
    assert!(
        fake.reads.load(Ordering::SeqCst) >= 2,
        "the machine was read again after the change"
    );
}

/// A move whose machine ends on the worker it left, paused, with no call-off
/// said, is never answered as one that succeeded.
#[tokio::test]
async fn a_waited_move_that_leaves_the_machine_on_its_source_fails() {
    let fake = serve_as(true).await;
    let output = vx(
        &fake,
        &["machine", "move", "mch_1", "--to", "worker-1", "--wait"],
    )
    .await;
    let printed = String::from_utf8_lossy(&output.stdout);
    let said = String::from_utf8_lossy(&output.stderr);
    assert_ne!(output.status.code(), Some(0), "out: {printed}\nerr: {said}");
    assert!(
        !printed.contains("is on"),
        "no success is printed: {printed}"
    );
    assert!(
        said.contains("the move did not take the machine there"),
        "{said}"
    );
    assert!(
        said.contains("worker-0") && said.contains("paused"),
        "{said}"
    );
}
