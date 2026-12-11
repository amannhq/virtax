use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use tonic::transport::Server;
use virtax_cluster::proto::{Change, CreateNetwork, change};
use virtax_cluster::{Cluster, Common, Learner, Node, NodeAddress, NodeName, Position, ports};

const PATIENCE: Duration = Duration::from_secs(20);

struct Up {
    cluster: Arc<Cluster>,
    stop: CancellationToken,
}

fn serve(cluster: &Arc<Cluster>, address: IpAddr, control: bool) -> CancellationToken {
    let stop = CancellationToken::new();
    tokio::spawn(virtax_program::serve_tcp(
        Server::builder().add_service(cluster.replica()),
        SocketAddr::new(address, ports::REPLICA),
        stop.clone(),
    ));
    if control {
        tokio::spawn(virtax_program::serve_tcp(
            Server::builder().add_service(cluster.nodes()),
            SocketAddr::new(address, ports::NODES),
            stop.clone(),
        ));
    }
    stop
}

async fn control(common: &Common, keep: &Path) -> Up {
    let control = common.controls[0].clone();
    let address: IpAddr = control.at.as_str().parse().expect("an IP address");
    let cluster = Arc::new(
        Cluster::start(Node::Control(control), common.clone(), &keep.join("ctl-0"))
            .await
            .expect("the control node starts"),
    );
    let stop = serve(&cluster, address, true);
    Up { cluster, stop }
}

fn ingress_node(at: Ipv4Addr) -> Learner {
    Learner::Ingress(virtax_cluster::Ingress {
        name: NodeName::from("virtax-ingress-0".to_owned()),
        at: NodeAddress::from(at.to_string()),
    })
}

async fn ingress(common: &Common, at: Ipv4Addr, keep: &Path) -> Up {
    let cluster = Arc::new(
        Cluster::start(
            Node::Learner(ingress_node(at)),
            common.clone(),
            &keep.join("ingress"),
        )
        .await
        .expect("the ingress node starts"),
    );
    let stop = serve(&cluster, at.into(), false);
    Up { cluster, stop }
}

async fn propose(cluster: &Cluster, id: &str) -> Position {
    let change = Change {
        change: Some(change::Change::CreateNetwork(CreateNetwork {
            id: id.to_owned(),
            made: None,
            described: None,
            range: None,
        })),
    };
    tokio::time::timeout(PATIENCE, async {
        loop {
            match cluster.proposer().propose(change.clone()).await {
                Ok((at, _)) => return at,
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    })
    .await
    .expect("a change is agreed in time")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ingress_node_on_an_empty_copy_serves_the_state_a_snapshot_gave_it_with_nothing_agreed_after()
 {
    tokio::time::timeout(Duration::from_secs(120), async {
        let [_, b, c, _] = virtax_program::testing::loopback().octets();
        let (control_at, ingress_at) = (Ipv4Addr::new(127, b, c, 41), Ipv4Addr::new(127, b, c, 42));
        let common: Common = toml::from_str(&format!(
            "controls = [{{ name = \"ctl-0\", at = \"{control_at}\" }}]\nkek = \"kek\"\nnode_key = \"node\""
        ))
        .expect("the configuration reads");
        let keep = tempfile::tempdir().expect("a directory");
        let control = control(&common, keep.path()).await;
        let first = ingress(&common, ingress_at, keep.path()).await;
        propose(&control.cluster, "net-0").await;
        control
            .cluster
            .learns(&ingress_node(ingress_at))
            .await
            .expect("the leader takes the ingress node");
        let last = propose(&control.cluster, "net-1").await;
        tokio::time::timeout(PATIENCE, first.cluster.repository().reached(last))
            .await
            .expect("the ingress node has it all")
            .expect("the ingress node is not held up");
        first.stop.cancel();
        drop(first);
        tokio::time::sleep(Duration::from_millis(500)).await;
        std::fs::remove_dir_all(keep.path().join("ingress")).expect("the copy is wiped");
        let proof = virtax_cluster::proof::NodeProof::new(common.node_key.as_ref());
        let channel = virtax_program::tcp_channel(&control_at.to_string(), ports::NODES)
            .expect("a channel to the control node");
        virtax_cluster::proto::nodes_client::NodesClient::with_interceptor(channel, proof.carry())
            .compact(virtax_cluster::proto::CompactRequest {})
            .await
            .expect("the control node compacts its log, so the ingress node gets a snapshot");

        let again = ingress(&common, ingress_at, keep.path()).await;
        let stop = CancellationToken::new();
        let mut learned = virtax_ingress::cluster::learn(
            Arc::clone(again.cluster.repository()),
            None,
            Vec::new(),
            stop.clone(),
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            while learned.borrow_and_update().at < last.0 {
                learned.changed().await.expect("the ingress node goes on learning");
            }
        })
        .await
        .expect("the ingress node serves the snapshot's state within two seconds, with nothing agreed after it");
        stop.cancel();
        again.stop.cancel();
        control.stop.cancel();
    })
    .await
    .expect("the test finishes within two minutes");
}

async fn agreed(cluster: &Cluster, change: change::Change) -> Position {
    let change = Change {
        change: Some(change),
    };
    tokio::time::timeout(PATIENCE, async {
        loop {
            match cluster.proposer().propose(change.clone()).await {
                Ok((at, Some(_))) => return at,
                _ => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    })
    .await
    .expect("a change is agreed in time")
}

/// What the ingress serves is learned from the whole state, its kinds held
/// as tables too: the HTTP challenges and the cluster's own names, each in
/// the order the state lists them.
#[tokio::test(flavor = "multi_thread")]
async fn an_ingress_node_learns_the_challenges_and_own_names_in_the_state_s_order() {
    use virtax_cluster::proto as p;
    tokio::time::timeout(Duration::from_secs(120), async {
        let [_, b, c, _] = virtax_program::testing::loopback().octets();
        let (control_at, ingress_at) = (Ipv4Addr::new(127, b, c, 43), Ipv4Addr::new(127, b, c, 44));
        let common: Common = toml::from_str(&format!(
            "controls = [{{ name = \"ctl-0\", at = \"{control_at}\" }}]\nkek = \"kek\"\nnode_key = \"node\""
        ))
        .expect("the configuration reads");
        let keep = tempfile::tempdir().expect("a directory");
        let control = control(&common, keep.path()).await;
        let node = ingress(&common, ingress_at, keep.path()).await;
        control
            .cluster
            .learns(&ingress_node(ingress_at))
            .await
            .expect("the leader takes the ingress node");
        let http = || {
            Some(p::IssuerChosen {
                name: "le".to_owned(),
                proof: p::Proof::Http01 as i32,
            })
        };
        agreed(
            &control.cluster,
            change::Change::IssueCertificate(p::IssueCertificate {
                id: "c-1".to_owned(),
                hostnames: vec!["app.example.com".to_owned()],
                issuer: http(),
                ..Default::default()
            }),
        )
        .await;
        agreed(
            &control.cluster,
            change::Change::Prove(p::Prove {
                certificate: "c-1".to_owned(),
                dns: Vec::new(),
                http: ["t2", "t1"]
                    .into_iter()
                    .map(|token| p::Http01 {
                        token: token.to_owned(),
                        answer: format!("{token}.print"),
                        hostname: "app.example.com".to_owned(),
                        certificate: String::new(),
                    })
                    .collect(),
            }),
        )
        .await;
        let named = |program: p::own_name::Program, hostname: &str| {
            let mut name = p::OwnName {
                hostname: hostname.to_owned(),
                certificate: format!("c-{hostname}"),
                ..Default::default()
            };
            name.set_program(program);
            p::set_own_names::Named {
                name: Some(name),
                issuer: http(),
            }
        };
        let last = agreed(
            &control.cluster,
            change::Change::SetOwnNames(p::SetOwnNames {
                names: vec![
                    named(p::own_name::Program::Console, "z.example.com"),
                    named(p::own_name::Program::Api, "a.example.com"),
                ],
                made: None,
            }),
        )
        .await;
        let stop = CancellationToken::new();
        let mut learned = virtax_ingress::cluster::learn(
            Arc::clone(node.cluster.repository()),
            None,
            Vec::new(),
            stop.clone(),
        );
        tokio::time::timeout(PATIENCE, async {
            while learned.borrow_and_update().at < last.0 {
                learned.changed().await.expect("the ingress node goes on learning");
            }
        })
        .await
        .expect("the ingress node learns every change");
        let view = learned.borrow().clone();
        let virtax_ingress::state::View {
            challenges,
            own_names,
            ..
        } = &*view;
        assert_eq!(
            challenges
                .iter()
                .map(|challenge| challenge.token.as_str())
                .collect::<Vec<_>>(),
            ["t2", "t1"],
            "the challenges, in the state's order"
        );
        assert_eq!(
            own_names
                .iter()
                .map(|own| own.hostname.to_string())
                .collect::<Vec<_>>(),
            ["z.example.com", "a.example.com"],
            "the own names, in the state's order"
        );
        stop.cancel();
        node.stop.cancel();
        control.stop.cancel();
    })
    .await
    .expect("the test finishes within two minutes");
}
