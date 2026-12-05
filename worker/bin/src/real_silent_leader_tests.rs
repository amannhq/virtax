use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use virtax_cluster::proto::{self as cluster, change::Change};
use virtax_cluster::{Common, Learner, Node, NodeAddress, NodeName, ports};

use super::{Fitted, Real};

const PATIENCE: Duration = Duration::from_secs(30);
const REPORTS: usize = 40;

/// This test process's own addresses on loopback, one prefix for all of them.
static PREFIX: std::sync::LazyLock<Ipv4Addr> =
    std::sync::LazyLock::new(virtax_program::testing::loopback);

fn at(d: u8) -> Ipv4Addr {
    let [_, b, c, _] = PREFIX.octets();
    Ipv4Addr::new(127, b, c, d)
}

/// Where control node `n` is known to the cluster, through its forwarder.
const KNOWN: u8 = 220;
/// Where control node `n` serves, behind its forwarder.
const SERVED: u8 = 224;
const WORKER: u8 = 228;

fn common() -> Common {
    let controls = (0..3)
        .map(|n| format!("{{ name = \"ctl-{n}\", at = \"{}\" }}", at(KNOWN + n)))
        .collect::<Vec<_>>()
        .join(", ");
    toml::from_str(&format!(
        "controls = [{controls}]\nkek = \"kek\"\nnode_key = \"node key\""
    ))
    .expect("the configuration reads")
}

/// Copies connections from `from` to `to` until `silent` turns true; from
/// then on it takes no connection and passes nothing on, and holds open every
/// connection it took, as a host that stops answering does.
async fn forward(from: SocketAddr, to: SocketAddr, silent: watch::Receiver<bool>) {
    let listener = TcpListener::bind(from)
        .await
        .expect("the forwarder listens");
    loop {
        let mut silenced = silent.clone();
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((inbound, _)) = accepted else { continue };
                tokio::spawn(pipe(inbound, to, silent.clone()));
            }
            () = async { drop(silenced.wait_for(|silent| *silent).await) } => {
                let _held = listener;
                std::future::pending::<()>().await;
                return;
            }
        }
    }
}

async fn pipe(inbound: TcpStream, to: SocketAddr, mut silent: watch::Receiver<bool>) {
    let Ok(outbound) = TcpStream::connect(to).await else {
        return;
    };
    let (mut inbound_read, mut inbound_write) = inbound.into_split();
    let (mut outbound_read, mut outbound_write) = outbound.into_split();
    tokio::select! {
        _ = async {
            tokio::join!(
                tokio::io::copy(&mut inbound_read, &mut outbound_write),
                tokio::io::copy(&mut outbound_read, &mut inbound_write),
            )
        } => {}
        () = async { drop(silent.wait_for(|silent| *silent).await) } => {
            let _held = (inbound_read, inbound_write, outbound_read, outbound_write);
            std::future::pending::<()>().await;
        }
    }
}

struct Up {
    cluster: Arc<virtax_cluster::Cluster>,
    silent: watch::Sender<bool>,
    agreed: Arc<Mutex<Vec<(Instant, cluster::Change)>>>,
}

async fn up(common: &Common, n: u8, keep: &Path, stop: &CancellationToken) -> Up {
    let control = common.controls[usize::from(n)].clone();
    let cluster = Arc::new(
        virtax_cluster::Cluster::start(
            Node::Control(control.clone()),
            common.clone(),
            &keep.join(control.name.as_str()),
        )
        .await
        .expect("the control node starts"),
    );
    let (known, served) = (IpAddr::V4(at(KNOWN + n)), IpAddr::V4(at(SERVED + n)));
    let (silent, silenced) = watch::channel(false);
    for port in [ports::REPLICA, ports::NODES] {
        tokio::spawn(forward(
            SocketAddr::new(known, port),
            SocketAddr::new(served, port),
            silenced.clone(),
        ));
    }
    tokio::spawn(virtax_program::serve_tcp(
        tonic::transport::Server::builder().add_service(cluster.replica()),
        SocketAddr::new(served, ports::REPLICA),
        stop.clone(),
    ));
    tokio::spawn(virtax_program::serve_tcp(
        tonic::transport::Server::builder().add_service(cluster.nodes()),
        SocketAddr::new(served, ports::NODES),
        stop.clone(),
    ));
    let agreed = Arc::new(Mutex::new(Vec::new()));
    let mut heard = cluster
        .repository()
        .subscribe()
        .expect("a copy of the state");
    let keeping = Arc::clone(&agreed);
    tokio::spawn(async move {
        while let Ok(change) = heard.recv().await {
            keeping
                .lock()
                .expect("the agreed changes are not poisoned")
                .push((Instant::now(), change.change));
        }
    });
    Up {
        cluster,
        silent,
        agreed,
    }
}

fn worker() -> Learner {
    Learner::Worker(virtax_cluster::Worker {
        name: NodeName::from("worker-0".to_owned()),
        at: NodeAddress::from(at(WORKER).to_string()),
    })
}

fn waiting(n: usize) -> cluster::Reported {
    cluster::Reported {
        reported: Some(cluster::reported::Reported::Waiting(
            cluster::reported::Waiting {
                machine: format!("mch_{n:02}"),
                why: Some("waits for the test".to_owned()),
            },
        )),
        ..Default::default()
    }
}

/// The worker's reports as `agreed` holds them, in their order: when each
/// was heard, its machine and its stamp.
fn reports(agreed: &[(Instant, cluster::Change)]) -> Vec<(Instant, String, (u64, u64))> {
    agreed
        .iter()
        .flat_map(|(when, change)| {
            let reports: Vec<&cluster::Reported> = match &change.change {
                Some(Change::Reported(one)) => vec![one],
                Some(Change::ReportedMany(many)) => many.reports.iter().collect(),
                _ => Vec::new(),
            };
            reports.into_iter().filter_map(move |reported| {
                let Some(cluster::reported::Reported::Waiting(waiting)) = &reported.reported else {
                    return None;
                };
                (reported.by == "worker-0").then(|| {
                    (
                        *when,
                        waiting.machine.clone(),
                        (reported.incarnation, reported.sequence),
                    )
                })
            })
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_s_reports_reach_the_new_leader_in_order_and_once_when_the_leader_goes_silent() {
    let keep = tempfile::tempdir().unwrap();
    let common = common();
    let stop = CancellationToken::new();
    let mut controls = Vec::new();
    for n in 0..3 {
        controls.push(up(&common, n, keep.path(), &stop).await);
    }
    let real = Real::start(
        Node::Learner(worker()),
        common.clone(),
        &keep.path().join("worker-0"),
        Vec::new(),
        Fitted {
            kernel: "/kernel".into(),
            command_line: String::new(),
            firmware: None,
            inside: None,
            kek: None,
        },
    )
    .await
    .unwrap();
    tokio::spawn(virtax_program::serve_tcp(
        tonic::transport::Server::builder().add_service(real.cluster().replica()),
        SocketAddr::new(IpAddr::V4(at(WORKER)), ports::REPLICA),
        stop.clone(),
    ));
    tokio::time::timeout(PATIENCE, async {
        loop {
            if let Some(leader) = controls.iter().find(|up| up.cluster.is_leader())
                && leader.cluster.learns(&worker()).await.is_ok()
                && real.cluster().leader().is_some()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the worker learns from a leader");

    let mut queued = BTreeMap::new();
    let mut silenced = None;
    for n in 0..REPORTS {
        if n == REPORTS / 3 {
            let leader = controls
                .iter()
                .position(|up| up.cluster.is_leader())
                .expect("a control node leads");
            controls[leader]
                .silent
                .send(true)
                .expect("the forwarders listen");
            controls[leader].cluster.stop().await;
            silenced = Some((leader, Instant::now()));
        }
        queued.insert(format!("mch_{n:02}"), Instant::now());
        real.propose(waiting(n));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (gone, silent_since) = silenced.expect("the leader went silent");
    let left: Vec<&Up> = controls
        .iter()
        .enumerate()
        .filter_map(|(n, up)| (n != gone).then_some(up))
        .collect();
    let (leader, elected) = tokio::time::timeout(PATIENCE, async {
        loop {
            if let Some(leader) = left.iter().find(|up| up.cluster.is_leader()) {
                return (*leader, Instant::now());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("another control node leads");
    let heard = tokio::time::timeout(PATIENCE, async {
        loop {
            let heard = reports(&leader.agreed.lock().expect("not poisoned"));
            let machines: std::collections::BTreeSet<&String> =
                heard.iter().map(|(_, machine, _)| machine).collect();
            if machines.len() == REPORTS {
                return heard;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("every report reaches the new leader");

    let mut stamps: BTreeMap<&str, std::collections::BTreeSet<(u64, u64)>> = BTreeMap::new();
    for (_, machine, stamp) in &heard {
        stamps.entry(machine).or_default().insert(*stamp);
    }
    assert!(
        stamps.values().all(|stamps| stamps.len() == 1),
        "a report is never stamped again, so it is applied once: {stamps:?}"
    );
    let mut newest = (0, 0);
    let mut first: Vec<&str> = Vec::new();
    for (_, machine, stamp) in &heard {
        if *stamp > newest {
            newest = *stamp;
            first.push(machine);
        } else {
            assert!(
                first.contains(&machine.as_str()),
                "a report the cluster ignores as not newer is one it applied before: {machine}"
            );
        }
    }
    let expected: Vec<String> = (0..REPORTS).map(|n| format!("mch_{n:02}")).collect();
    assert_eq!(
        first, expected,
        "the reports are applied in the order they were made"
    );
    for (when, machine, _) in &heard {
        let since = queued[machine].max(elected);
        if *when > since {
            assert!(
                *when - since < Duration::from_secs(5),
                "{machine} reached the new leader {:?} after it was made and a leader was elected \
                 (silent at {:?}, elected {:?} after)",
                *when - since,
                silent_since,
                elected - silent_since
            );
        }
    }

    stop.cancel();
    for up in left {
        up.cluster.stop().await;
    }
}
