use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use tonic::transport::Server;
use virtax_cluster::proto::{Change, CreateNetwork, change};
use virtax_cluster::{Cluster, Common, Control, Node, Position, ports};

const PATIENCE: Duration = Duration::from_secs(20);

fn addresses(count: u8) -> Vec<Ipv4Addr> {
    let [_, b, c, _] = virtax_program::testing::loopback().octets();
    (1..=count).map(|d| Ipv4Addr::new(127, b, c, d)).collect()
}

fn common(addresses: &[Ipv4Addr]) -> Common {
    let controls = addresses
        .iter()
        .enumerate()
        .map(|(n, address)| format!("{{ name = \"ctl-{n}\", at = \"{address}\" }}"))
        .collect::<Vec<_>>()
        .join(", ");
    toml::from_str(&format!(
        "controls = [{controls}]\nkek = \"kek\"\nnode_key = \"node\""
    ))
    .expect("the configuration reads")
}

struct Up {
    cluster: Arc<Cluster>,
    stop: CancellationToken,
}

async fn up(common: &Common, n: usize, keep: &Path) -> Up {
    let control: Control = common.controls[n].clone();
    let address: IpAddr = control
        .at
        .as_str()
        .parse()
        .expect("a control node's address is an IP address");
    let cluster = Arc::new(
        Cluster::start(
            Node::Control(control),
            common.clone(),
            &keep.join(format!("ctl-{n}")),
        )
        .await
        .expect("the node starts"),
    );
    let stop = CancellationToken::new();
    tokio::spawn(virtax_program::serve_tcp(
        Server::builder().add_service(cluster.replica()),
        SocketAddr::new(address, ports::REPLICA),
        stop.clone(),
    ));
    tokio::spawn(virtax_program::serve_tcp(
        Server::builder().add_service(cluster.nodes()),
        SocketAddr::new(address, ports::NODES),
        stop.clone(),
    ));
    Up { cluster, stop }
}

fn network(id: &str) -> Change {
    Change {
        change: Some(change::Change::CreateNetwork(CreateNetwork {
            id: id.to_owned(),
            made: None,
            described: None,
        })),
    }
}

async fn propose(cluster: &Cluster, change: Change) -> Position {
    tokio::time::timeout(PATIENCE, async {
        loop {
            match cluster.proposer().propose(change.clone()).await {
                Ok((at, outcome)) => {
                    assert!(outcome.is_some());
                    return at;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    })
    .await
    .expect("a change is agreed in time")
}

async fn reached(cluster: &Cluster, at: Position) {
    tokio::time::timeout(PATIENCE, cluster.repository().reached(at))
        .await
        .expect("the change reaches the node in time");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_control_node_agrees_alone_and_keeps_what_it_agreed() {
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        let keep = tempfile::tempdir().unwrap();
        let common = common(&addresses(1)[..1]);
        let node = up(&common, 0, keep.path()).await;
        let first = propose(&node.cluster, network("net-1")).await;
        let second = propose(&node.cluster, network("net-2")).await;
        assert!(second > first);
        reached(&node.cluster, second).await;
        node.stop.cancel();
        drop(node);
        tokio::time::sleep(Duration::from_millis(500)).await;

        let again = up(&common, 0, keep.path()).await;
        reached(&again.cluster, second).await;
        let third = propose(&again.cluster, network("net-3")).await;
        assert!(third > second);
        again.stop.cancel();
    })
    .await
    .expect("the test finishes within two minutes");
}

#[tokio::test(flavor = "multi_thread")]
async fn three_control_nodes_agree_and_any_of_them_proposes() {
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        let keep = tempfile::tempdir().unwrap();
        let common = common(
            &addresses(3)[1..]
                .iter()
                .copied()
                .chain([addresses(4)[3]])
                .collect::<Vec<_>>(),
        );
        let mut nodes = Vec::new();
        for n in 0..3 {
            nodes.push(up(&common, n, keep.path()).await);
        }
        let mut last = Position::default();
        for (n, node) in nodes.iter().enumerate() {
            last = propose(&node.cluster, network(&format!("net-{n}"))).await;
        }
        for node in &nodes {
            reached(&node.cluster, last).await;
            assert!(node.cluster.leader().is_some());
        }
        for node in nodes {
            node.stop.cancel();
        }
    })
    .await
    .expect("the test finishes within two minutes");
}

async fn learner(common: &Common, address: std::net::Ipv4Addr, keep: &Path) -> Up {
    let worker = virtax_cluster::Worker {
        name: virtax_cluster::NodeName::from("worker-0".to_owned()),
        at: virtax_cluster::NodeAddress::from(address.to_string()),
    };
    let cluster = Arc::new(
        Cluster::start(
            Node::Learner(virtax_cluster::Learner::Worker(worker)),
            common.clone(),
            &keep.join("worker-0"),
        )
        .await
        .expect("the learner starts"),
    );
    let stop = CancellationToken::new();
    tokio::spawn(virtax_program::serve_tcp(
        Server::builder().add_service(cluster.replica()),
        SocketAddr::new(address.into(), ports::REPLICA),
        stop.clone(),
    ));
    Up { cluster, stop }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_learner_whose_copy_was_lost_learns_everything_again() {
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        let keep = tempfile::tempdir().expect("a directory");
        let all = addresses(9);
        let common = common(&all[4..5]);
        let control = up(&common, 0, keep.path()).await;
        let at = all[8];
        let worker = learner(&common, at, keep.path()).await;
        propose(&control.cluster, network("net-0")).await;
        control
            .cluster
            .learns(&virtax_cluster::Learner::Worker(virtax_cluster::Worker {
                name: virtax_cluster::NodeName::from("worker-0".to_owned()),
                at: virtax_cluster::NodeAddress::from(at.to_string()),
            }))
            .await
            .expect("the leader takes the learner");
        let first = propose(&control.cluster, network("net-1")).await;
        reached(&worker.cluster, first).await;

        worker.stop.cancel();
        drop(worker);
        tokio::time::sleep(Duration::from_millis(500)).await;
        std::fs::remove_dir_all(keep.path().join("worker-0")).expect("the copy is wiped");
        let again = learner(&common, at, keep.path()).await;
        let second = propose(&control.cluster, network("net-2")).await;
        reached(&again.cluster, second).await;
        let (_, state) = again.cluster.repository().agreed();
        assert_eq!(state.networks.len(), 3);
        again.stop.cancel();
        control.stop.cancel();
    })
    .await
    .expect("the test finishes within two minutes");
}
