use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use tonic::transport::Server;
use virtax_cluster::proto::{Change, CreateNetwork, ProposeRequest, change};
use virtax_cluster::state::Networks;
use virtax_cluster::{
    Cluster, Common, Control, LARGEST_CHANGE, Learner, Node, NodeAddress, NodeName, NotProposed,
    Position, Worker, ports,
};

const PATIENCE: Duration = Duration::from_secs(30);

fn addresses(count: u8) -> Vec<Ipv4Addr> {
    let [_, b, c, _] = virtax_program::testing::loopback().octets();
    (1..=count).map(|d| Ipv4Addr::new(127, b, c, d)).collect()
}

fn common(control: Ipv4Addr) -> Common {
    toml::from_str(&format!(
        "controls = [{{ name = \"ctl-0\", at = \"{control}\" }}]\nkek = \"kek\"\nnode_key = \"node\""
    ))
    .expect("the configuration reads")
}

struct Up {
    cluster: Arc<Cluster>,
    stop: CancellationToken,
}

fn serve(cluster: &Arc<Cluster>, address: IpAddr, nodes: bool) -> CancellationToken {
    let stop = CancellationToken::new();
    tokio::spawn(virtax_program::serve_tcp(
        Server::builder().add_service(cluster.replica()),
        SocketAddr::new(address, ports::REPLICA),
        stop.clone(),
    ));
    if nodes {
        tokio::spawn(virtax_program::serve_tcp(
            Server::builder().add_service(cluster.nodes()),
            SocketAddr::new(address, ports::NODES),
            stop.clone(),
        ));
    }
    stop
}

async fn control(common: &Common, keep: &Path) -> Up {
    let control: Control = common.controls[0].clone();
    let address: IpAddr = control.at.as_str().parse().expect("an IP address");
    let cluster = Arc::new(
        Cluster::start(Node::Control(control), common.clone(), &keep.join("ctl-0"))
            .await
            .expect("the control node starts"),
    );
    let stop = serve(&cluster, address, true);
    Up { cluster, stop }
}

fn worker(at: Ipv4Addr) -> Learner {
    Learner::Worker(Worker {
        name: NodeName::from("worker-0".to_owned()),
        at: NodeAddress::from(at.to_string()),
    })
}

async fn learner(common: &Common, at: Ipv4Addr, keep: &Path) -> Up {
    let cluster = Arc::new(
        Cluster::start(
            Node::Learner(worker(at)),
            common.clone(),
            &keep.join("worker-0"),
        )
        .await
        .expect("the learner starts"),
    );
    let stop = serve(&cluster, at.into(), false);
    Up { cluster, stop }
}

fn network(id: String) -> Change {
    Change {
        change: Some(change::Change::CreateNetwork(CreateNetwork {
            id,
            made: None,
            described: None,
            range: None,
        })),
    }
}

/// A change that takes `size` bytes, give or take a few.
fn sized(size: usize) -> Change {
    network("n".repeat(size.saturating_sub(8)))
}

async fn propose(cluster: &Cluster, change: Change) -> Position {
    tokio::time::timeout(PATIENCE, async {
        loop {
            match cluster.proposer().propose(change.clone()).await {
                Ok((at, _)) => return at,
                Err(NotProposed::TooLarge { size, most }) => {
                    panic!("a change of {size} bytes is refused, over {most}")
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
        .expect("the change reaches the node in time")
        .expect("the node is not held up");
}

async fn joined(common: &Common, keep: &Path, at: Ipv4Addr) -> (Up, Up) {
    let leader = self::control(common, keep).await;
    let learner = self::learner(common, at, keep).await;
    propose(&leader.cluster, network("net-0".to_owned())).await;
    leader
        .cluster
        .learns(&worker(at))
        .await
        .expect("the leader takes the learner");
    let first = propose(&leader.cluster, network("net-1".to_owned())).await;
    reached(&learner.cluster, first).await;
    (leader, learner)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_near_the_largest_size_and_the_small_ones_after_it_reach_a_learner() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let keep = tempfile::tempdir().expect("a directory");
        let all = addresses(17);
        let common = common(all[15]);
        let (leader, learner) = joined(&common, keep.path(), all[16]).await;

        let large = sized(LARGEST_CHANGE - 64);
        assert!(prost::Message::encoded_len(&large) <= LARGEST_CHANGE);
        let (proposer, mut last) = (Arc::clone(&leader.cluster), Position::default());
        let large = tokio::spawn(async move { propose(&proposer, large).await });
        for n in 0..20 {
            last = last.max(propose(&leader.cluster, network(format!("small-{n}"))).await);
        }
        let large = large.await.expect("the large change is proposed");
        reached(&learner.cluster, large.max(last)).await;
        let (_, state) = learner.cluster.repository().agreed();
        for n in 0..20 {
            assert!(
                state
                    .table::<Networks>()
                    .get(&format!("small-{n}"))
                    .is_some(),
                "small-{n} reached the learner"
            );
        }
        learner.stop.cancel();
        leader.stop.cancel();
    })
    .await
    .expect("the test finishes within two minutes");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proposal_over_the_largest_size_is_refused_and_the_next_change_still_reaches_every_node()
{
    tokio::time::timeout(Duration::from_secs(120), async {
        let keep = tempfile::tempdir().expect("a directory");
        let all = addresses(20);
        let common = common(all[18]);
        let (leader, learner) = joined(&common, keep.path(), all[19]).await;

        let over = sized(LARGEST_CHANGE + 64);
        let size = prost::Message::encoded_len(&over);
        assert!(size > LARGEST_CHANGE);
        for proposer in [&leader.cluster, &learner.cluster] {
            assert_eq!(
                proposer.proposer().propose(over.clone()).await.unwrap_err(),
                NotProposed::TooLarge {
                    size,
                    most: LARGEST_CHANGE
                },
                "refused on the leader and on a node that passes it on"
            );
        }

        let proof = virtax_cluster::proof::NodeProof::new(common.node_key.as_ref());
        let channel = virtax_program::tcp_channel(&all[18].to_string(), ports::NODES)
            .expect("a channel to the control node");
        let refused = virtax_cluster::proto::nodes_client::NodesClient::with_interceptor(
            channel,
            proof.carry(),
        )
        .propose(ProposeRequest {
            from: "worker-0".to_owned(),
            change: Some(over),
            trace: None,
        })
        .await
        .expect_err("a node that does not check first is refused by the leader");
        assert_eq!(refused.code(), tonic::Code::InvalidArgument);
        assert!(!virtax_cluster::never_proposed(&refused));

        let next = propose(&learner.cluster, network("after".to_owned())).await;
        reached(&leader.cluster, next).await;
        reached(&learner.cluster, next).await;
        let (_, state) = learner.cluster.repository().agreed();
        assert!(
            state
                .table::<Networks>()
                .get(&String::from("after"))
                .is_some()
        );
        assert!(
            state
                .table::<Networks>()
                .in_order()
                .all(|known| known.id.len() < 64)
        );
        learner.stop.cancel();
        leader.stop.cancel();
    })
    .await
    .expect("the test finishes within two minutes");
}
