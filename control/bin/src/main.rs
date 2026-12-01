use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::Parser;
use tonic::transport::Server;
use tower::Layer;
use virtax_cluster::{Cluster, Configuration, Control, Node, ports};

use crate::api::Api;

mod access;
mod api;
mod cluster;
mod disk;
mod failure;
mod gate;
mod health;
mod machine;
mod network;
mod point;
mod secret;
mod signing;
mod things;
use virtax_control_api::access::access_server::AccessServer;
use virtax_control_api::certificate::certificate_server::{self, CertificateServer};
use virtax_control_api::cluster::cluster_server::ClusterServer;
use virtax_control_api::disk::disk_server::DiskServer;
use virtax_control_api::fs::fs_server::{self, FsServer};
use virtax_control_api::gateway::gateway_server::{self, GatewayServer};
use virtax_control_api::guest_service::guest_service_server::{self, GuestServiceServer};
use virtax_control_api::host::host_server::{self, HostServer};
use virtax_control_api::host_service::host_service_server::{self, HostServiceServer};
use virtax_control_api::inside::inside_server::{self, InsideServer};
use virtax_control_api::issuer::issuer_server::{self, IssuerServer};
use virtax_control_api::machine::machine_server::MachineServer;
use virtax_control_api::network::network_server::NetworkServer;
use virtax_control_api::point::point_server::PointServer;
use virtax_control_api::port::port_server::{self, PortServer};
use virtax_control_api::range::range_server::{self, RangeServer};
use virtax_control_api::secret::secret_server::SecretServer;
use virtax_control_api::zone::zone_server::{self, ZoneServer};

#[derive(Parser)]
struct Flags {
    #[arg(long)]
    config: PathBuf,
    #[arg(long)]
    open: bool,
}

impl range_server::Range for Api {}
impl port_server::Port for Api {}
impl gateway_server::Gateway for Api {}
impl host_server::Host for Api {}
impl zone_server::Zone for Api {}
impl issuer_server::Issuer for Api {}
impl certificate_server::Certificate for Api {}
impl host_service_server::HostService for Api {}
impl guest_service_server::GuestService for Api {}
impl inside_server::Inside for Api {}
impl fs_server::Fs for Api {}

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
    let cluster = Cluster::start(node, common, &own.keep.join("control")).await?;
    let replica = cluster.replica();
    let nodes = cluster.nodes();
    let open = flags.open;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let api = Api::new(Arc::new(cluster), open);

    let gate = gate::Gate::new(api.clone(), open);
    let stop = virtax_program::stop_on_signals()?;
    tokio::spawn(health::check(api.clone(), stop.clone()));
    tokio::try_join!(
        virtax_program::serve_tcp(
            Server::builder()
                .add_service(gate.layer(ClusterServer::new(api.clone())))
                .add_service(gate.layer(NetworkServer::new(api.clone())))
                .add_service(gate.layer(DiskServer::new(api.clone())))
                .add_service(gate.layer(MachineServer::new(api.clone())))
                .add_service(gate.layer(PointServer::new(api.clone())))
                .add_service(gate.layer(RangeServer::new(api.clone())))
                .add_service(gate.layer(PortServer::new(api.clone())))
                .add_service(gate.layer(GatewayServer::new(api.clone())))
                .add_service(gate.layer(HostServer::new(api.clone())))
                .add_service(gate.layer(ZoneServer::new(api.clone())))
                .add_service(gate.layer(IssuerServer::new(api.clone())))
                .add_service(gate.layer(CertificateServer::new(api.clone())))
                .add_service(gate.layer(SecretServer::new(api.clone())))
                .add_service(gate.layer(AccessServer::new(api.clone())))
                .add_service(gate.layer(HostServiceServer::new(api.clone())))
                .add_service(gate.layer(GuestServiceServer::new(api.clone())))
                .add_service(gate.layer(InsideServer::new(api.clone())))
                .add_service(gate.layer(FsServer::new(api))),
            SocketAddr::new(own.listen, virtax_control_api::PORT),
            stop.clone(),
        ),
        virtax_program::serve_tcp(
            Server::builder().add_service(nodes),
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
