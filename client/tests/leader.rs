use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use prost::Message;
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::codegen::BoxStream;
use tonic::transport::Server;
use tonic::{Code, Request, Response, Status};
use virtax_client::api::cluster::cluster_server::{Cluster, ClusterServer};
use virtax_client::api::cluster::{LeadershipAnswer, LeadershipRequest, NodesAnswer, NodesRequest};
use virtax_client::{ApiName, LEADER_WAIT, Services, Waiting, reach, reach_addresses};

#[derive(Clone, PartialEq, Message)]
struct Any {
    #[prost(string, tag = "1")]
    type_url: String,
    #[prost(bytes = "vec", tag = "2")]
    value: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
struct RpcStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
    #[prost(message, repeated, tag = "3")]
    details: Vec<Any>,
}

fn refused(code: Code, reason: &str, name: &str) -> Status {
    let details = RpcStatus {
        code: code as i32,
        message: reason.to_owned(),
        details: vec![Any {
            type_url: format!("type.googleapis.com/{name}"),
            value: Vec::new(),
        }],
    }
    .encode_to_vec();
    Status::with_details(code, reason, details.into())
}

fn no_leader() -> Status {
    refused(
        Code::Unavailable,
        "no control node is leading right now",
        "virtax.cluster.NoLeader",
    )
}

struct Fake {
    refusals: usize,
    refusal: fn() -> Status,
    asked: Arc<AtomicUsize>,
}

#[tonic::async_trait]
impl Cluster for Fake {
    async fn nodes(&self, _: Request<NodesRequest>) -> Result<Response<NodesAnswer>, Status> {
        if self.asked.fetch_add(1, Ordering::SeqCst) < self.refusals {
            return Err((self.refusal)());
        }
        Ok(Response::new(NodesAnswer {
            controls: Vec::new(),
            members: Vec::new(),
            leader: Some("two".to_owned()),
        }))
    }

    async fn leadership(
        &self,
        _: Request<LeadershipRequest>,
    ) -> Result<Response<BoxStream<LeadershipAnswer>>, Status> {
        Ok(Response::new(Box::pin(tokio_stream::pending())))
    }
}

async fn fake(refusals: usize, refusal: fn() -> Status) -> (Services, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("a port");
    let at: SocketAddr = listener.local_addr().expect("its address");
    let asked = Arc::new(AtomicUsize::new(0));
    let fake = Fake {
        refusals,
        refusal,
        asked: Arc::clone(&asked),
    };
    tokio::spawn(
        Server::builder()
            .add_service(ClusterServer::new(fake))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    (reach_addresses(vec![at], None), asked)
}

fn watched(services: &Services) -> Arc<AtomicBool> {
    let seen = Arc::new(AtomicBool::new(false));
    let mut waiting = services.waiting();
    let into = Arc::clone(&seen);
    tokio::spawn(async move {
        while waiting.changed().await.is_ok() {
            if waiting.borrow().leader {
                into.store(true, Ordering::SeqCst);
            }
        }
    });
    seen
}

#[tokio::test]
async fn a_call_refused_for_want_of_a_leader_is_made_again_until_it_is_answered() {
    let (mut services, asked) = fake(3, no_leader).await;
    let waited = watched(&services);
    let answer = services
        .cluster
        .nodes(NodesRequest {})
        .await
        .expect("an answer once there is a leader")
        .into_inner();
    assert_eq!(answer.leader.as_deref(), Some("two"));
    assert_eq!(asked.load(Ordering::SeqCst), 4);
    tokio::task::yield_now().await;
    assert!(waited.load(Ordering::SeqCst));
    assert_eq!(*services.waiting().borrow(), Waiting::default());
}

#[tokio::test(start_paused = true)]
async fn after_ten_seconds_without_a_leader_the_caller_is_given_the_refusal() {
    let (mut services, asked) = fake(usize::MAX, no_leader).await;
    let started = tokio::time::Instant::now();
    let refused = services
        .cluster
        .nodes(NodesRequest {})
        .await
        .expect_err("no answer without a leader");
    let waited = started.elapsed();
    assert_eq!(refused.code(), Code::Unavailable);
    assert_eq!(refused.message(), "no control node is leading right now");
    assert!(waited >= LEADER_WAIT - Duration::from_secs(1), "{waited:?}");
    assert!(waited <= LEADER_WAIT, "{waited:?}");
    assert!(asked.load(Ordering::SeqCst) > 3);
    assert_eq!(*services.waiting().borrow(), Waiting::default());
}

#[tokio::test]
async fn any_other_failure_is_given_at_once() {
    let (mut services, asked) = fake(1, || {
        refused(
            Code::Unavailable,
            "the worker does not answer",
            "virtax.machine.Unreachable",
        )
    })
    .await;
    let refused = services
        .cluster
        .nodes(NodesRequest {})
        .await
        .expect_err("the refusal");
    assert_eq!(refused.message(), "the worker does not answer");
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    let (mut services, asked) = fake(1, || {
        Status::unavailable("no control node is leading right now")
    })
    .await;
    services
        .cluster
        .nodes(NodesRequest {})
        .await
        .expect_err("a refusal without the detail is not waited out");
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn one_silent_address_says_that_it_is_one_node() {
    let api: ApiName = "127.77.9.1".parse().expect("an API name");
    let mut services = reach(&api, None).await.expect("the API to be found");
    let refused = services
        .cluster
        .nodes(NodesRequest {})
        .await
        .expect_err("nothing answers");
    assert_eq!(refused.code(), Code::Unavailable);
    assert_eq!(
        refused.message(),
        "no control node of the API answers: 127.77.9.1 is the address of one control node, through which no other can be reached; the API's name in DNS answers with every control node"
    );
}
