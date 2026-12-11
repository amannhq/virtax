use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use virtax_cluster::proto::{Change, CreateStore, change};
use virtax_cluster::{Common, Learner, Node, NodeAddress, NodeName, Position, ports};

use super::{Fitted, Real};
use crate::cluster::Cluster as _;

const PATIENCE: Duration = Duration::from_secs(20);

/// This test's own addresses on loopback, one prefix for all of them.
static PREFIX: std::sync::LazyLock<Ipv4Addr> =
    std::sync::LazyLock::new(virtax_program::testing::loopback);

fn at(d: u8) -> Ipv4Addr {
    let [_, b, c, _] = PREFIX.octets();
    Ipv4Addr::new(127, b, c, d)
}

fn serve(cluster: &virtax_cluster::Cluster, at: Ipv4Addr, control: bool, stop: &CancellationToken) {
    let address = IpAddr::V4(at);
    tokio::spawn(virtax_program::serve_tcp(
        tonic::transport::Server::builder().add_service(cluster.replica()),
        SocketAddr::new(address, ports::REPLICA),
        stop.clone(),
    ));
    if control {
        tokio::spawn(virtax_program::serve_tcp(
            tonic::transport::Server::builder().add_service(cluster.nodes()),
            SocketAddr::new(address, ports::NODES),
            stop.clone(),
        ));
    }
}

fn worker(at: Ipv4Addr) -> Learner {
    Learner::Worker(virtax_cluster::Worker {
        name: NodeName::from("worker-0".to_owned()),
        at: NodeAddress::from(at.to_string()),
    })
}

async fn propose(cluster: &virtax_cluster::Cluster, change: change::Change) -> Position {
    let change = Change {
        change: Some(change),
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

async fn start(common: &Common, keep: &Path) -> (Arc<virtax_cluster::Cluster>, Arc<Real>) {
    let control = common.controls[0].clone();
    let cluster = Arc::new(
        virtax_cluster::Cluster::start(Node::Control(control), common.clone(), &keep.join("ctl-0"))
            .await
            .expect("the control node starts"),
    );
    let real = Real::start(
        Node::Learner(worker(at(62))),
        common.clone(),
        &keep.join("worker-0"),
        Vec::new(),
        Fitted {
            kernel: "/kernel".into(),
            command_line: String::new(),
            firmware: None,
            inside: None,
            kek: common.kek.clone(),
        },
    )
    .await
    .expect("the worker starts");
    (cluster, real)
}

/// A secret a machine is given is opened from the store the worker learned,
/// a kind held as a table: a store of two secrets made after another store.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_opens_a_secret_from_the_store_it_learned() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let common: Common = toml::from_str(&format!(
            "controls = [{{ name = \"ctl-0\", at = \"{}\" }}]\nkek = \"kek\"\nnode_key = \"node key\"",
            at(61)
        ))
        .expect("the configuration reads");
        let kek = common.kek.clone().expect("a kek");
        let keep = tempfile::tempdir().expect("a directory");
        let (control, real) = start(&common, keep.path()).await;
        let stop = CancellationToken::new();
        serve(&control, at(61), true, &stop);
        serve(real.cluster(), at(62), false, &stop);
        tokio::time::timeout(PATIENCE, async {
            while control.learns(&worker(at(62))).await.is_err() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the leader takes the worker in");
        let sealed = |plain: &[u8]| virtax_cluster::kek::seal(&kek, plain).expect("sealed");
        propose(
            &control,
            change::Change::CreateStore(CreateStore {
                id: String::from("sto-z"),
                sealed: HashMap::from([(String::from("other"), sealed(b"OTHER"))]),
                ..Default::default()
            }),
        )
        .await;
        let last = propose(
            &control,
            change::Change::CreateStore(CreateStore {
                id: String::from("sto-a"),
                sealed: HashMap::from([
                    (String::from("token"), sealed(b"TOKEN")),
                    (String::from("pass"), sealed(b"PASS")),
                ]),
                ..Default::default()
            }),
        )
        .await;
        tokio::time::timeout(PATIENCE, real.cluster().repository().reached(last))
            .await
            .expect("the worker has it all")
            .expect("the worker is not held up");
        assert!(
            real.secret("sto-a", "token").as_deref() == Some(&b"TOKEN"[..]),
            "the secret opened from its store"
        );
        assert!(
            real.secret("sto-z", "other").as_deref() == Some(&b"OTHER"[..]),
            "and from the other store"
        );
        assert!(real.secret("sto-a", "missing").is_none());
        assert!(real.secret("sto-none", "token").is_none());
        stop.cancel();
    })
    .await
    .expect("the test finishes within two minutes");
}
