//! Learners fed by a control node across the raise to rules 3, over the
//! network: one that learned before the raise, and one that joins after it and
//! so is sent compact entries before it has applied the raising change itself.
//! Both end where the control node is, and again after they start anew on
//! their logs of both forms.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use tonic::transport::Server;
use virtax_cluster::proto::{Change, CreateNetwork, RaiseRules, change};
use virtax_cluster::{Cluster, Common, Learner, Node, NodeAddress, NodeName, Worker, ports};

const PATIENCE: Duration = Duration::from_secs(20);

/// This test process's own addresses on loopback, one prefix for all of them.
static PREFIX: std::sync::LazyLock<Ipv4Addr> =
    std::sync::LazyLock::new(virtax_program::testing::loopback);

fn at(d: u8) -> Ipv4Addr {
    let [_, b, c, _] = PREFIX.octets();
    Ipv4Addr::new(127, b, c, d)
}

struct Up {
    cluster: Arc<Cluster>,
    stop: CancellationToken,
}

async fn started(node: Node, common: &Common, keep: &Path, address: Ipv4Addr) -> Up {
    let control = matches!(node, Node::Control(_));
    let cluster = Arc::new(
        Cluster::start(node, common.clone(), keep)
            .await
            .expect("the node starts"),
    );
    let stop = CancellationToken::new();
    tokio::spawn(virtax_program::serve_tcp(
        Server::builder().add_service(cluster.replica()),
        SocketAddr::new(IpAddr::V4(address), ports::REPLICA),
        stop.clone(),
    ));
    if control {
        tokio::spawn(virtax_program::serve_tcp(
            Server::builder().add_service(cluster.nodes()),
            SocketAddr::new(IpAddr::V4(address), ports::NODES),
            stop.clone(),
        ));
    }
    Up { cluster, stop }
}

fn worker(name: &str, address: Ipv4Addr) -> Learner {
    Learner::Worker(Worker {
        name: NodeName::from(name.to_owned()),
        at: NodeAddress::from(address.to_string()),
    })
}

async fn proposed(cluster: &Cluster, change: change::Change) {
    let (at, outcome) = cluster
        .proposer()
        .propose(Change {
            change: Some(change),
        })
        .await
        .expect("agreed");
    assert!(
        matches!(outcome, Some(virtax_cluster::apply::Outcome::Done(_))),
        "{outcome:?}"
    );
    cluster.repository().reached(at).await.expect("reached");
}

fn network(id: &str) -> change::Change {
    change::Change::CreateNetwork(CreateNetwork {
        id: id.to_owned(),
        made: None,
        described: None,
        range: None,
    })
}

/// Waits until `learner` has what `control` has.
async fn caught_up(control: &Cluster, learner: &Cluster, case: &str) {
    tokio::time::timeout(PATIENCE, async {
        loop {
            let (at, state) = control.repository().agreed();
            let (there, theirs) = learner.repository().agreed();
            if there >= at && *theirs == *state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{case}: the learner catches up"));
}

#[tokio::test(flavor = "multi_thread")]
async fn learners_fed_across_the_raise_to_rules_three_end_where_the_control_node_is() {
    let keep = tempfile::tempdir().expect("a directory");
    let common: Common = toml::from_str(&format!(
        "controls = [{{ name = \"ctl-0\", at = \"{}\" }}]\nkek = \"kek\"\nnode_key = \"node\"",
        at(10)
    ))
    .expect("the configuration reads");
    let control = started(
        Node::Control(common.controls[0].clone()),
        &common,
        &keep.path().join("ctl-0"),
        at(10),
    )
    .await;
    tokio::time::timeout(PATIENCE, async {
        while !control.cluster.is_leader() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the control node leads");

    let early = started(
        Node::Learner(worker("w-early", at(11))),
        &common,
        &keep.path().join("w-early"),
        at(11),
    )
    .await;
    control
        .cluster
        .learns(&worker("w-early", at(11)))
        .await
        .expect("learns");
    for n in 0..20 {
        proposed(&control.cluster, network(&format!("before-{n}"))).await;
    }
    caught_up(&control.cluster, &early.cluster, "before the raise").await;
    proposed(
        &control.cluster,
        change::Change::RaiseRules(RaiseRules { to: 3 }),
    )
    .await;
    for n in 0..20 {
        proposed(&control.cluster, network(&format!("after-{n}"))).await;
    }
    caught_up(&control.cluster, &early.cluster, "fed across the raise").await;
    assert_eq!(
        virtax_cluster::rules_of(&early.cluster.repository().agreed().1),
        3
    );

    let late = started(
        Node::Learner(worker("w-late", at(12))),
        &common,
        &keep.path().join("w-late"),
        at(12),
    )
    .await;
    control
        .cluster
        .learns(&worker("w-late", at(12)))
        .await
        .expect("learns");
    caught_up(
        &control.cluster,
        &late.cluster,
        "a learner sent compact entries from before the raise, before it applied the raise itself",
    )
    .await;

    for (learner, name, d) in [(early, "w-early", 11), (late, "w-late", 12)] {
        learner.stop.cancel();
        learner.cluster.stop().await;
        drop(learner);
        let again = started(
            Node::Learner(worker(name, at(d))),
            &common,
            &keep.path().join(name),
            at(d),
        )
        .await;
        caught_up(
            &control.cluster,
            &again.cluster,
            &format!("{name} started again on its log of both forms"),
        )
        .await;
        proposed(&control.cluster, network(&format!("{name}-again"))).await;
        caught_up(
            &control.cluster,
            &again.cluster,
            &format!("{name} after that"),
        )
        .await;
        again.stop.cancel();
        again.cluster.stop().await;
    }
    control.stop.cancel();
    control.cluster.stop().await;
}
