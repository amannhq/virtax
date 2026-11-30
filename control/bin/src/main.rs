use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::Parser;
use tonic::transport::{Channel, Server};
use virtax_cluster::proto::replica_client::ReplicaClient;
use virtax_cluster::{Cluster, Configuration, Control, Node, ports};
use virtax_control_api::cluster::cluster_server::{self, ClusterServer};
use virtax_control_api::disk::disk_server::{self, DiskServer};
use virtax_control_api::machine::machine_server::{self, MachineServer};
use virtax_control_api::network::network_server::{self, NetworkServer};
use virtax_control_api::point::point_server::{self, PointServer};

#[derive(Parser)]
struct Flags {
    #[arg(long)]
    config: PathBuf,
}

#[derive(Clone)]
#[expect(dead_code, reason = "no operation of the control API is built yet")]
struct Api {
    cluster: Arc<Cluster>,
    replicas: Vec<ReplicaClient<Channel>>,
}

impl cluster_server::Cluster for Api {}
impl network_server::Network for Api {}
impl disk_server::Disk for Api {}
impl machine_server::Machine for Api {}
impl point_server::Point for Api {}

#[tokio::main]
async fn main() -> ExitCode {
    virtax_program::logs();
    match run(Flags::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(flags: Flags) -> anyhow::Result<()> {
    let Configuration { common, own } = Configuration::load(&flags.config)?;
    let node = Node::Control(Control {
        name: own.name,
        at: own.at,
    });
    let cluster = Cluster::new(node, common)?;
    let replicas = cluster
        .controls()
        .iter()
        .filter(|control| &control.name != cluster.node().name())
        .map(|control| {
            virtax_program::tcp_channel(control.at.as_str(), ports::REPLICA).map(ReplicaClient::new)
        })
        .collect::<Result<_, _>>()?;
    let replica = cluster.replica();
    let api = Api {
        cluster: Arc::new(cluster),
        replicas,
    };

    let stop = virtax_program::stop_on_signals()?;
    tokio::try_join!(
        virtax_program::serve_tcp(
            Server::builder()
                .add_service(ClusterServer::new(api.clone()))
                .add_service(NetworkServer::new(api.clone()))
                .add_service(DiskServer::new(api.clone()))
                .add_service(MachineServer::new(api.clone()))
                .add_service(PointServer::new(api)),
            SocketAddr::new(own.listen, virtax_control_api::PORT),
            stop.clone(),
        ),
        virtax_program::serve_tcp(
            Server::builder().add_service(virtax_cluster::proposer::nodes()),
            SocketAddr::new(own.listen, ports::NODES),
            stop.clone(),
        ),
        virtax_program::serve_tcp(
            Server::builder().add_service(replica),
            SocketAddr::new(own.listen, ports::REPLICA),
            stop,
        ),
    )?;
    Ok(())
}
