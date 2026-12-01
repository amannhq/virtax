use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::codegen::BoxStream;
use tonic::transport::Server;
use tonic::{Request, Response, Status};
use virtax_client::api::cluster::cluster_server::{Cluster, ClusterServer};
use virtax_client::api::cluster::{LeadershipAnswer, LeadershipRequest, NodesAnswer, NodesRequest};
use virtax_client::reach_addresses;

#[derive(Clone, Copy)]
enum Leadership {
    Refused,
    Ended,
}

struct Healthy(Leadership);

#[tonic::async_trait]
impl Cluster for Healthy {
    async fn nodes(&self, _: Request<NodesRequest>) -> Result<Response<NodesAnswer>, Status> {
        Ok(Response::new(NodesAnswer {
            controls: Vec::new(),
            members: Vec::new(),
            leader: Some("one".to_owned()),
        }))
    }

    async fn leadership(
        &self,
        _: Request<LeadershipRequest>,
    ) -> Result<Response<BoxStream<LeadershipAnswer>>, Status> {
        match self.0 {
            Leadership::Refused => Err(Status::unauthenticated(
                "the call does not prove who is calling",
            )),
            Leadership::Ended => Ok(Response::new(Box::pin(tokio_stream::empty()))),
        }
    }
}

async fn healthy(leadership: Leadership) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("a port");
    let at = listener.local_addr().expect("its address");
    tokio::spawn(
        Server::builder()
            .add_service(ClusterServer::new(Healthy(leadership)))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    at
}

async fn every_call_is_quick(leadership: Leadership) {
    let mut services = reach_addresses(vec![healthy(leadership).await], None);
    for call in 0..12 {
        let started = Instant::now();
        services
            .cluster
            .nodes(NodesRequest {})
            .await
            .expect("an answer from a healthy node");
        let took = started.elapsed();
        assert!(
            took < Duration::from_secs(1),
            "call {call} took {took:?} to a healthy single control node"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[tokio::test]
async fn a_healthy_node_that_refuses_to_tell_its_leader_answers_every_call_at_once() {
    every_call_is_quick(Leadership::Refused).await;
}

#[tokio::test]
async fn a_healthy_node_whose_leadership_stream_ends_answers_every_call_at_once() {
    every_call_is_quick(Leadership::Ended).await;
}
