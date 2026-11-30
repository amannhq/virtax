use std::net::SocketAddr;

use virtax_cluster::ports;
use virtax_cluster::proto::nodes_client::NodesClient;
use virtax_cluster::proto::replica_client::ReplicaClient;
use virtax_cluster::proto::{
    LearnRequest, ProposeRequest, RestoreRequest, UsageRequest, VoteRequest,
};
use virtax_control_api::cluster::cluster_client::ClusterClient;
use virtax_control_api::disk::disk_client::DiskClient;
use virtax_control_api::machine::machine_client::MachineClient;
use virtax_control_api::network::network_client::NetworkClient;
use virtax_control_api::point::point_client::PointClient;
use virtax_control_api::{PORT, cluster, disk, machine, network, point};
use virtax_program::testing::{Running, loopback, tcp, unimplemented};

#[tokio::test]
async fn starts_answers_every_operation_unimplemented_and_stops() {
    let directory = tempfile::tempdir().unwrap();
    let address = loopback();
    let config = directory.path().join("control.toml");
    std::fs::write(
        &config,
        format!(
            r#"
            [common]
            controls = [{{ name = "ctl-0", at = "{address}" }}]

            [own]
            name = "ctl-0"
            at = "{address}"
            listen = "{address}"
            "#
        ),
    )
    .unwrap();
    let mut running = Running::start(
        env!("CARGO_BIN_EXE_virtax-control"),
        &["--config", config.to_str().unwrap()],
    );

    let api = tcp(&mut running, SocketAddr::new(address.into(), PORT)).await;
    let mut clusters = ClusterClient::new(api.clone());
    unimplemented(clusters.join(cluster::JoinRequest::default()).await);
    unimplemented(clusters.drain(cluster::DrainRequest::default()).await);
    unimplemented(clusters.leave(cluster::LeaveRequest::default()).await);
    unimplemented(clusters.nodes(cluster::NodesRequest::default()).await);
    unimplemented(
        clusters
            .leadership(cluster::LeadershipRequest::default())
            .await,
    );
    unimplemented(clusters.events(cluster::EventsRequest::default()).await);

    let mut networks = NetworkClient::new(api.clone());
    unimplemented(networks.create(network::CreateRequest::default()).await);
    unimplemented(networks.get(network::GetRequest::default()).await);
    unimplemented(networks.list(network::ListRequest::default()).await);
    unimplemented(networks.remove(network::RemoveRequest::default()).await);

    let mut disks = DiskClient::new(api.clone());
    unimplemented(disks.create(disk::CreateRequest::default()).await);
    unimplemented(disks.from_image(disk::FromImageRequest::default()).await);
    unimplemented(disks.copy(disk::CopyRequest::default()).await);
    unimplemented(disks.get(disk::GetRequest::default()).await);
    unimplemented(disks.list(disk::ListRequest::default()).await);
    unimplemented(disks.ready(disk::ReadyRequest::default()).await);
    unimplemented(disks.remove(disk::RemoveRequest::default()).await);

    let mut machines = MachineClient::new(api.clone());
    unimplemented(machines.create(machine::CreateRequest::default()).await);
    unimplemented(machines.get(machine::GetRequest::default()).await);
    unimplemented(machines.list(machine::ListRequest::default()).await);
    unimplemented(machines.remove(machine::RemoveRequest::default()).await);
    unimplemented(machines.start(machine::StartRequest::default()).await);
    unimplemented(machines.stop(machine::StopRequest::default()).await);
    unimplemented(machines.pause(machine::PauseRequest::default()).await);
    unimplemented(machines.resume(machine::ResumeRequest::default()).await);
    unimplemented(
        machines
            .hibernate(machine::HibernateRequest::default())
            .await,
    );
    unimplemented(machines.wake(machine::WakeRequest::default()).await);
    unimplemented(machines.capture(machine::CaptureRequest::default()).await);
    unimplemented(machines.r#move(machine::MoveRequest::default()).await);

    let mut points = PointClient::new(api);
    unimplemented(points.get(point::GetRequest::default()).await);
    unimplemented(points.list(point::ListRequest::default()).await);
    unimplemented(points.ready(point::ReadyRequest::default()).await);
    unimplemented(points.remove(point::RemoveRequest::default()).await);

    let mut nodes =
        NodesClient::new(tcp(&mut running, SocketAddr::new(address.into(), ports::NODES)).await);
    unimplemented(nodes.propose(ProposeRequest::default()).await);
    unimplemented(nodes.usage(UsageRequest::default()).await);

    let mut replica = ReplicaClient::new(
        tcp(
            &mut running,
            SocketAddr::new(address.into(), ports::REPLICA),
        )
        .await,
    );
    unimplemented(replica.learn(LearnRequest::default()).await);
    unimplemented(replica.restore(RestoreRequest::default()).await);
    unimplemented(replica.vote(VoteRequest::default()).await);

    drop((clusters, networks, disks, machines, points, nodes, replica));
    assert!(running.stop().await.success());
}
