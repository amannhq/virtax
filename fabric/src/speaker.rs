use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;

use crate::codec::Message;
use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::config::{EvpnConfig, Link};
use crate::link::{Carried, LinkEvent};
use crate::reconcile::{Applied, Gate, Learned, Reconciler, Table};
use crate::rib::{LinkSession, Network, Rib};
use crate::wire::{
    Family, Mark, Own, Prefix, RouteTarget, Targets, Vni, announce, announce_endpoint, end_of_rib,
    withdraw,
};

const READ_AGAIN: std::time::Duration = std::time::Duration::from_secs(10);
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NetworkId(String);

impl NetworkId {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

impl fmt::Display for NetworkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connected {
    pub network: NetworkId,
    pub vni: Vni,
    pub import: BTreeSet<RouteTarget>,
    pub export: Targets,
    pub range: Ipv4Net,
    pub nets: BTreeSet<Ipv4Addr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotTold(pub NetworkId);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkState {
    pub link: Link,
    pub up: bool,
    pub passed_over: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub links: Vec<LinkState>,
    pub connected: Vec<(NetworkId, usize, usize)>,
}

#[derive(Debug)]
pub enum Request {
    Know(Vec<Connected>, oneshot::Sender<usize>),
    Connect(Connected, oneshot::Sender<NetworkId>),
    Disconnect(NetworkId, oneshot::Sender<Result<NetworkId, NotTold>>),
    Hold(
        NetworkId,
        Ipv4Addr,
        oneshot::Sender<Result<Ipv4Addr, NotTold>>,
    ),
    Release(
        NetworkId,
        Ipv4Addr,
        oneshot::Sender<Result<Ipv4Addr, NotTold>>,
    ),
    Seen(oneshot::Sender<Seen>),
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    networks: Vec<KeptNetwork>,
}

#[derive(Debug, Serialize, Deserialize)]
struct KeptNetwork {
    network: NetworkId,
    mark: u16,
    vni: u32,
    import: Vec<String>,
    export: Vec<String>,
    range: Ipv4Net,
    nets: Vec<Ipv4Addr>,
}

#[derive(Debug)]
pub struct Record {
    path: PathBuf,
    networks: BTreeMap<NetworkId, (Mark, Connected)>,
}

impl Record {
    #[must_use]
    pub fn load(path: PathBuf) -> Self {
        let kept: Kept = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let networks = kept
            .networks
            .into_iter()
            .filter_map(|kept| {
                let targets =
                    |texts: &[String]| texts.iter().filter_map(|text| text.parse().ok()).collect();
                let connected = Connected {
                    network: kept.network.clone(),
                    vni: Vni::new(kept.vni).ok()?,
                    import: targets(&kept.import),
                    export: Targets::new(targets(&kept.export)).ok()?,
                    range: kept.range,
                    nets: kept.nets.into_iter().collect(),
                };
                Some((kept.network, (Mark::new(kept.mark), connected)))
            })
            .collect();
        Self { path, networks }
    }

    fn save(&self) {
        let kept = Kept {
            networks: self
                .networks
                .values()
                .map(|(mark, connected)| KeptNetwork {
                    network: connected.network.clone(),
                    mark: mark.get(),
                    vni: connected.vni.get(),
                    import: connected.import.iter().map(ToString::to_string).collect(),
                    export: connected
                        .export
                        .get()
                        .iter()
                        .map(ToString::to_string)
                        .collect(),
                    range: connected.range,
                    nets: connected.nets.iter().copied().collect(),
                })
                .collect(),
        };
        let written = serde_json::to_vec_pretty(&kept)
            .map_err(std::io::Error::other)
            .and_then(|bytes| {
                let fresh = self.path.with_extension("fresh");
                std::fs::write(&fresh, bytes)?;
                std::fs::rename(&fresh, &self.path)
            });
        if let Err(error) = written {
            tracing::warn!(path = %self.path.display(), %error, "what the speaker announces was not recorded");
        }
    }

    fn mark_for(&self, network: &NetworkId) -> Mark {
        if let Some((mark, _)) = self.networks.get(network) {
            return *mark;
        }
        let used: BTreeSet<u16> = self.networks.values().map(|(mark, _)| mark.get()).collect();
        Mark::new(
            (1..=u16::MAX)
                .find(|number| !used.contains(number))
                .unwrap_or(u16::MAX),
        )
    }

    fn put(&mut self, connected: Connected) {
        let mark = self.mark_for(&connected.network);
        self.networks
            .insert(connected.network.clone(), (mark, connected));
    }

    #[must_use]
    pub fn prefixes(&self) -> BTreeSet<Prefix> {
        self.networks
            .values()
            .filter(|(_, connected)| !connected.nets.is_empty())
            .flat_map(|(mark, connected)| {
                std::iter::once(connected.range)
                    .chain(connected.nets.iter().map(|address| Ipv4Net::from(*address)))
                    .map(|block| Prefix {
                        mark: *mark,
                        vni: connected.vni,
                        block,
                        targets: connected.export.clone(),
                    })
            })
            .collect()
    }

    fn networks(&self) -> Vec<Network> {
        self.networks
            .values()
            .map(|(_, connected)| Network {
                vni: connected.vni,
                import: connected.import.clone(),
                range: connected.range,
            })
            .collect()
    }
}

pub struct Pending {
    pub sent: Vec<oneshot::Receiver<()>>,
    pub answer: Box<dyn FnOnce() + Send>,
}

pub struct Core<T, L> {
    own: Own,
    links: Vec<Link>,
    carried: BTreeMap<Link, mpsc::UnboundedSender<Carried>>,
    up: BTreeMap<Link, Ipv6Addr>,
    indexes: BTreeMap<Link, u32>,
    record: Record,
    rib: Rib,
    reconciler: Reconciler<T, L>,
    gate: Gate,
    read_at: Option<Instant>,
}

impl<T: Table, L: Learned> Core<T, L> {
    pub fn new(
        config: &EvpnConfig,
        own: Own,
        carried: BTreeMap<Link, mpsc::UnboundedSender<Carried>>,
        record: Record,
        reconciler: Reconciler<T, L>,
        gate: Gate,
    ) -> Self {
        let indexes: BTreeMap<Link, u32> = config
            .links()
            .iter()
            .filter_map(|link| {
                let index =
                    std::fs::read_to_string(format!("/sys/class/net/{link}/ifindex")).ok()?;
                Some((link.clone(), index.trim().parse().ok()?))
            })
            .collect();
        let carrier = |link: &Link| {
            std::fs::read_to_string(format!("/sys/class/net/{link}/carrier"))
                .map_or(true, |carrier| carrier.trim() == "1")
        };
        let rib = Rib::new(
            config.endpoint(),
            config.links().iter().map(|link| {
                (
                    link.clone(),
                    indexes.get(link).copied().unwrap_or(0),
                    carrier(link),
                )
            }),
        );
        Self {
            own,
            links: config.links().to_vec(),
            carried,
            up: BTreeMap::new(),
            indexes,
            record,
            rib,
            reconciler,
            gate,
            read_at: None,
        }
    }

    fn send(&self, link: &Link, messages: Vec<Message>, sent: Option<oneshot::Sender<()>>) {
        if let Some(carried) = self.carried.get(link) {
            let _ = carried.send(Carried::Send(messages, sent));
        }
    }

    fn everything(&self, link: &Link, own_link_local: Ipv6Addr) {
        let prefixes: Vec<Prefix> = self.record.prefixes().into_iter().collect();
        let mut messages = vec![announce_endpoint(self.own, own_link_local)];
        messages.extend(announce(self.own, &prefixes));
        messages.push(end_of_rib(Family::Ipv4));
        messages.push(end_of_rib(Family::Evpn));
        self.send(link, messages, None);
    }

    fn told(&mut self, before: &BTreeSet<Prefix>) -> Vec<oneshot::Receiver<()>> {
        self.record.save();
        let after = self.record.prefixes();
        let gone: Vec<Prefix> = before.difference(&after).cloned().collect();
        let new: Vec<Prefix> = after.difference(before).cloned().collect();
        if gone.is_empty() && new.is_empty() {
            return vec![];
        }
        let mut messages = withdraw(self.own.endpoint, &gone);
        messages.extend(announce(self.own, &new));
        let links: Vec<Link> = self.up.keys().cloned().collect();
        let mut sent_on = Vec::with_capacity(links.len());
        for link in links {
            let (sent, waiting) = oneshot::channel();
            self.send(&link, messages.clone(), Some(sent));
            sent_on.push(waiting);
        }
        self.reconcile();
        sent_on
    }

    pub fn reconcile(&mut self) {
        let now = Instant::now();
        if self.read_at.is_none_or(|at| now >= at + READ_AGAIN) {
            if let Err(error) = self.reconciler.refresh() {
                tracing::warn!(%error, "the host's routes and learned map could not be read again");
            }
            self.read_at = Some(now);
        }
        let wanted = self.rib.wanted(&self.record.networks());
        let removing = self.gate.removing(now, self.rib.all_said());
        let applied = self
            .reconciler
            .apply(&wanted, removing, &self.rib.carrying());
        if applied != Applied::default() {
            tracing::debug!(
                put = applied.put,
                taken = applied.taken,
                failed = applied.failed,
                crowded = applied.crowded,
                "the host made equal to what was heard"
            );
        }
    }

    pub fn link(&mut self, link: &Link, event: LinkEvent) {
        match event {
            LinkEvent::Up { agreed, own, index } => {
                tracing::info!(%link, peer = %agreed.peer_as, "a session is up");
                self.up.insert(link.clone(), own);
                self.indexes.insert(link.clone(), index);
                self.rib.session(
                    link,
                    index,
                    LinkSession::Up {
                        restarts: agreed.peer_restart.is_some(),
                    },
                );
                self.everything(link, own);
            }
            LinkEvent::Refresh => {
                if let Some(own) = self.up.get(link).copied() {
                    self.everything(link, own);
                }
            }
            LinkEvent::Heard(heard) => {
                if let Some(index) = self.index(link) {
                    self.rib.heard(link, index, heard);
                }
            }
            LinkEvent::Down(ended) => {
                tracing::info!(%link, ?ended, "a session ended; it is begun again");
                self.up.remove(link);
                self.read_at = None;
                if let Some(index) = self.index(link) {
                    self.rib.session(link, index, LinkSession::Down);
                }
            }
            LinkEvent::Carrier(up) => {
                self.read_at = None;
                if let Some(index) = self.index(link) {
                    self.rib.carrier(link, index, up);
                }
            }
            LinkEvent::Checked(change) => {
                let up = match change {
                    crate::bfd::Change::Up => Some(true),
                    crate::bfd::Change::Down(why) => why.is_path_failure().then_some(false),
                };
                if let (Some(index), Some(up)) = (self.index(link), up) {
                    self.rib.checked(link, index, up);
                }
            }
        }
        self.reconcile();
    }

    fn index(&self, link: &Link) -> Option<u32> {
        self.indexes.get(link).copied()
    }

    pub fn request(&mut self, request: Request) -> Option<Pending> {
        let before = self.record.prefixes();
        match request {
            Request::Know(connected, answer) => {
                let count = connected.len();
                let told: BTreeSet<NetworkId> =
                    connected.iter().map(|one| one.network.clone()).collect();
                self.record
                    .networks
                    .retain(|network, _| told.contains(network));
                for one in connected {
                    self.record.put(one);
                }
                let sent = self.told(&before);
                Some(Pending {
                    sent,
                    answer: Box::new(move || {
                        let _ = answer.send(count);
                    }),
                })
            }
            Request::Connect(connected, answer) => {
                let network = connected.network.clone();
                self.record.put(connected);
                let sent = self.told(&before);
                Some(Pending {
                    sent,
                    answer: Box::new(move || {
                        let _ = answer.send(network);
                    }),
                })
            }
            Request::Disconnect(network, answer) => {
                if self.record.networks.remove(&network).is_none() {
                    let _ = answer.send(Err(NotTold(network)));
                    return None;
                }
                let sent = self.told(&before);
                let result = Ok(network);
                Some(Pending {
                    sent,
                    answer: Box::new(move || {
                        let _ = answer.send(result);
                    }),
                })
            }
            Request::Hold(network, address, answer) => {
                let Some((_, connected)) = self.record.networks.get_mut(&network) else {
                    let _ = answer.send(Err(NotTold(network)));
                    return None;
                };
                connected.nets.insert(address);
                let sent = self.told(&before);
                Some(Pending {
                    sent,
                    answer: Box::new(move || {
                        let _ = answer.send(Ok(address));
                    }),
                })
            }
            Request::Release(network, address, answer) => {
                let Some((_, connected)) = self.record.networks.get_mut(&network) else {
                    let _ = answer.send(Err(NotTold(network)));
                    return None;
                };
                connected.nets.remove(&address);
                let sent = self.told(&before);
                Some(Pending {
                    sent,
                    answer: Box::new(move || {
                        let _ = answer.send(Ok(address));
                    }),
                })
            }
            Request::Seen(answer) => {
                let _ = answer.send(self.seen());
                None
            }
        }
    }

    #[must_use]
    pub fn seen(&self) -> Seen {
        let links = self
            .links
            .iter()
            .map(|link| LinkState {
                link: link.clone(),
                up: self.up.contains_key(link),
                passed_over: self.rib.passed_over(link),
            })
            .collect();
        let connected = self
            .record
            .networks
            .values()
            .map(|(_, connected)| {
                let network = Network {
                    vni: connected.vni,
                    import: connected.import.clone(),
                    range: connected.range,
                };
                let learned = self.rib.wanted(&[network]).learned.len();
                let announced = if connected.nets.is_empty() {
                    0
                } else {
                    connected.nets.len() + 1
                };
                (connected.network.clone(), learned, announced)
            })
            .collect();
        Seen { links, connected }
    }
}

#[cfg(test)]
#[path = "speaker_tests.rs"]
mod tests;
