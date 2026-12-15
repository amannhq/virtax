use std::collections::BTreeMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ipnet::Ipv4Net;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::time::{Instant, interval};
use tokio_util::sync::CancellationToken;

use crate::config::{EndpointAddress, Link, Node, NotAnEndpoint, Written, fits};
use crate::host::{HostCards, KernelTable, LazyLearned};
use crate::link::{self, Carried};
use crate::netlink;
use crate::reconcile::{Gate, Reconciler};
use crate::service::{Service, proto::speaker_server::SpeakerServer};
use crate::session::{Forwarding, HoldTime, Restart, Settings};
use crate::speaker::{Core, Pending, Record};
use crate::wire::{Own, RouterAddress};

pub const SOCKET: &str = "/run/virtax/speaker/speaker.sock";
pub const PINS: &str = "/sys/fs/bpf/virtax-net";
const RECORD: &str = "speaker.json";
const HOLD: HoldTime = match HoldTime::new(9) {
    Some(hold) => hold,
    None => panic!("a hold time of at least three seconds"),
};
const MOST_ROUTES: usize = 100_000;
const MACHINES: &str = "10.64.0.0/10";

#[derive(Debug, thiserror::Error)]
pub enum Begin {
    #[error("cannot read {}: {source}", path.display())]
    Unreadable { path: PathBuf, source: io::Error },
    #[error("{} is not a configuration the speaker can read: {why}", path.display())]
    NotAConfiguration { path: PathBuf, why: String },
    #[error("the node's address {0} names no IPv4 address on this host")]
    NodeNotFound(String),
    #[error("the configuration gives this worker's host no endpoint in a fabric")]
    NoEndpoint,
    #[error(transparent)]
    NotAnEndpoint(#[from] NotAnEndpoint),
    #[error(
        "the endpoint address {0} is on none of the host's cards: whoever installs the cluster puts it there"
    )]
    EndpointNotOnHost(EndpointAddress),
    #[error("the link {0} is not up: whoever installs the cluster brings it up")]
    LinkDown(Link),
    #[error("the host cannot be read: {0}")]
    Host(io::Error),
    #[error("the routes it left cannot be read back: {0}")]
    ReadBack(io::Error),
    #[error("cannot serve at {}: {why}", at.display())]
    Serve { at: PathBuf, why: String },
}

#[derive(Debug, Deserialize)]
struct View {
    #[serde(default)]
    common: CommonView,
    own: OwnView,
}

#[derive(Debug, Default, Deserialize)]
struct CommonView {
    addresses: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OwnView {
    at: String,
    keep: Option<PathBuf>,
    evpn: Option<Written>,
}

fn node_address(at: &str) -> Option<Ipv4Addr> {
    at.parse().ok().or_else(|| {
        (at, 0)
            .to_socket_addrs()
            .ok()?
            .find_map(|address| match address {
                SocketAddr::V4(address) => Some(*address.ip()),
                SocketAddr::V6(_) => None,
            })
    })
}

/// # Errors
///
/// When the speaker cannot begin: the configuration describes no endpoint this
/// host can have, or the host lacks what the endpoint needs.
pub async fn run(
    configuration: &Path,
    socket: &Path,
    pins: &Path,
    stop: CancellationToken,
) -> Result<(), Begin> {
    let text = std::fs::read_to_string(configuration).map_err(|source| Begin::Unreadable {
        path: configuration.to_owned(),
        source,
    })?;
    let view: View = toml::from_str(&text).map_err(|error| Begin::NotAConfiguration {
        path: configuration.to_owned(),
        why: error.to_string(),
    })?;
    let machines: Ipv4Net = view
        .common
        .addresses
        .as_deref()
        .unwrap_or(MACHINES)
        .parse()
        .map_err(|error| Begin::NotAConfiguration {
            path: configuration.to_owned(),
            why: format!("addresses: {error}"),
        })?;
    let node = Node {
        address: Some(
            node_address(&view.own.at).ok_or_else(|| Begin::NodeNotFound(view.own.at.clone()))?,
        ),
        machines,
    };
    let written = view.own.evpn.ok_or(Begin::NoEndpoint)?;
    let cards = HostCards::read().map_err(Begin::Host)?;
    let config = fits(&written, node, &cards)?;
    if !cards.holds(config.endpoint().get()) {
        return Err(Begin::EndpointNotOnHost(config.endpoint()));
    }
    if let Some(down) = config.links().iter().find(|link| !cards.is_up(link)) {
        return Err(Begin::LinkDown(down.clone()));
    }
    let endpoint = config.endpoint();
    let own = Own {
        as_number: config.as_number(),
        endpoint,
        router: RouterAddress::new(virtax_fabric_maps::router_address(endpoint.get().octets())),
    };
    let table = KernelTable::open(endpoint).map_err(Begin::Host)?;
    let reconciler =
        Reconciler::new(table, LazyLearned::new(pins.to_owned())).map_err(Begin::ReadBack)?;
    let found = reconciler.found_from_before();
    let gate = Gate::new(found, Instant::now());
    let record_path = view
        .own
        .keep
        .clone()
        .unwrap_or_else(|| PathBuf::from("/var/lib/virtax"))
        .join(RECORD);
    let settings = Settings {
        as_number: own.as_number,
        router_id: endpoint.get(),
        hold: HOLD,
        restart: match (found, record_path.exists()) {
            (true, _) => Restart::Restarted(Forwarding::Kept),
            (false, true) => Restart::Restarted(Forwarding::Lost),
            (false, false) => Restart::Fresh,
        },
        most_routes: MOST_ROUTES,
    };
    tracing::info!(%endpoint, as_number = %own.as_number, kept_from_before = found, "the speaker begins");

    let (events, mut events_in) = mpsc::unbounded_channel();
    let mut carried = BTreeMap::new();
    let mut by_index: BTreeMap<u32, mpsc::UnboundedSender<Carried>> = BTreeMap::new();
    for link in config.links() {
        let (to_link, from_core) = mpsc::unbounded_channel();
        if let Ok(index) = std::fs::read_to_string(format!("/sys/class/net/{link}/ifindex"))
            && let Ok(index) = index.trim().parse()
        {
            by_index.insert(index, to_link.clone());
        }
        carried.insert(link.clone(), to_link);
        tokio::spawn(link::run(
            link.clone(),
            settings,
            true,
            from_core,
            events.clone(),
        ));
    }
    let watched = netlink::watch_links(move |carrier| {
        if let Some(link) = by_index.get(&carrier.index) {
            let _ = link.send(Carried::Carrier(carrier.up));
        }
    });
    if let Err(error) = watched {
        tracing::warn!(%error, "the links' carrier is not followed: a link that loses it is found by its session and its check");
    }

    let record = Record::load(record_path);
    let mut core = Core::new(&config, own, carried, record, reconciler, gate);
    core.reconcile();

    let (requests, mut requests_in) = mpsc::unbounded_channel();
    if let Some(directory) = socket.parent() {
        std::fs::create_dir_all(directory).map_err(|error| Begin::Serve {
            at: socket.to_owned(),
            why: error.to_string(),
        })?;
    }
    let router = virtax_program::server().add_service(SpeakerServer::new(Service::new(
        requests,
        own.as_number,
        endpoint,
    )));
    let serving = {
        let at = socket.to_owned();
        let stop = stop.clone();
        tokio::spawn(async move { virtax_program::serve_unix(router, &at, stop).await })
    };

    let mut tick = interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            () = stop.cancelled() => break,
            Some((link, event)) = events_in.recv() => core.link(&link, event),
            Some(request) = requests_in.recv() => {
                if let Some(Pending { sent, answer }) = core.request(request) {
                    tokio::spawn(async move {
                        for one in sent {
                            let _ = one.await;
                        }
                        answer();
                    });
                }
            }
            _ = tick.tick() => core.reconcile(),
        }
    }
    match serving.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(Begin::Serve {
            at: socket.to_owned(),
            why: error.to_string(),
        }),
        Err(error) => Err(Begin::Serve {
            at: socket.to_owned(),
            why: error.to_string(),
        }),
    }
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
