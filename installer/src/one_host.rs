//! A cluster file whose nodes are all on one host, a single node: three programs side by side, each with an
//! address of its own on that host, from a small range the installer picks there. The installer tells that the
//! nodes are on one host from the host itself (its machine id), never from their addresses; the file's one
//! address, the host's own, stays where the API is reached from another computer and what the ranges give out.

use std::net::{Ipv4Addr, SocketAddr};

use anyhow::{Context, Result, bail};

use crate::spec::{ClusterSpec, MACHINE_ADDRESSES};

/// The ranges the nodes of a single node take their own addresses from, the first that meets no address and no
/// route of the host.
pub(crate) const RANGES: [Ipv4Addr; 3] = [
    Ipv4Addr::new(10, 255, 255, 248),
    Ipv4Addr::new(172, 31, 255, 248),
    Ipv4Addr::new(192, 168, 255, 248),
];

/// The length of a range's prefix: eight addresses.
pub(crate) const RANGE_PREFIX: u8 = 29;

/// The host's end of the pair the ingress node is set apart behind, which carries the range once it is there.
pub(crate) const HOST_END: &str = "vx-ing";

/// A block of IPv4 addresses: its first address and its prefix's length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Prefix {
    first: u32,
    length: u8,
}

impl Prefix {
    pub(crate) fn new(address: Ipv4Addr, length: u8) -> Self {
        let mask = mask(length);
        Self {
            first: u32::from(address) & mask,
            length,
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (address, length) = text.split_once('/').unwrap_or((text, "32"));
        let length: u8 = length.parse().ok().filter(|length| *length <= 32)?;
        Some(Self::new(address.parse().ok()?, length))
    }

    fn last(self) -> u32 {
        self.first | !mask(self.length)
    }

    pub(crate) fn meets(self, other: Self) -> bool {
        self.first <= other.last() && other.first <= self.last()
    }

    pub(crate) fn contains(self, address: Ipv4Addr) -> bool {
        self.meets(Self::new(address, 32))
    }
}

impl std::fmt::Display for Prefix {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}/{}", Ipv4Addr::from(self.first), self.length)
    }
}

fn mask(length: u8) -> u32 {
    u32::MAX.checked_shl(32 - u32::from(length)).unwrap_or(0)
}

/// What the host has that a range must not meet: its addresses and its routes, each with the device it is on.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) addresses: Vec<(Prefix, String)>,
    pub(crate) routes: Vec<(Prefix, String)>,
}

/// What `ip -o -4 addr show`, a line `---`, then `ip -4 route show table all` print on the host, read: a default
/// route meets every range and is left out, as is a route with no device.
pub(crate) fn seen(text: &str) -> Seen {
    let (addresses, routes) = text.split_once("\n---\n").unwrap_or((text, ""));
    let mut seen = Seen::default();
    for line in addresses.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let (Some(device), Some(at)) = (
            words.get(1),
            words
                .iter()
                .position(|word| *word == "inet")
                .and_then(|at| words.get(at + 1)),
        ) else {
            continue;
        };
        if let Some(prefix) = Prefix::parse(at) {
            seen.addresses.push((prefix, (*device).to_owned()));
        }
    }
    const KINDS: [&str; 10] = [
        "unicast",
        "local",
        "broadcast",
        "multicast",
        "anycast",
        "blackhole",
        "unreachable",
        "prohibit",
        "throw",
        "nat",
    ];
    for line in routes.lines() {
        let mut words = line.split_whitespace().peekable();
        if words.peek().is_some_and(|word| KINDS.contains(word)) {
            words.next();
        }
        let Some(to) = words.next() else {
            continue;
        };
        if to == "default" {
            continue;
        }
        let rest: Vec<&str> = words.collect();
        let device = rest
            .iter()
            .position(|word| *word == "dev")
            .and_then(|at| rest.get(at + 1))
            .map(|device| (*device).to_owned())
            .unwrap_or_default();
        if let Some(prefix) = Prefix::parse(to) {
            seen.routes.push((prefix, device));
        }
    }
    seen
}

/// The range for the nodes' own addresses on a host that has `seen`, beside the machines' `machines`: the one the
/// host's end of the pair already carries, the installer's own from a run before, else the first of [`RANGES`]
/// that meets no address and no route of the host and not the machines' addresses. None free: why each is not.
pub(crate) fn pick(seen: &Seen, machines: Prefix) -> std::result::Result<Prefix, Vec<String>> {
    let ranges = RANGES.map(|first| Prefix::new(first, RANGE_PREFIX));
    if let Some(ours) = ranges.into_iter().find(|range| {
        seen.addresses
            .iter()
            .any(|(at, device)| device == HOST_END && range.contains(Ipv4Addr::from(at.first)))
    }) {
        return Ok(ours);
    }
    let mut why = Vec::new();
    for range in ranges {
        let met = seen
            .addresses
            .iter()
            .find(|(at, _)| range.meets(*at))
            .map(|(at, device)| format!("{range} meets the host's address {at} on {device}"))
            .or_else(|| {
                seen.routes
                    .iter()
                    .find(|(to, _)| range.meets(*to))
                    .map(|(to, device)| match device.is_empty() {
                        true => format!("{range} meets the host's route to {to}"),
                        false => format!("{range} meets the host's route to {to} on {device}"),
                    })
            })
            .or_else(|| {
                range
                    .meets(machines)
                    .then(|| format!("{range} meets the machines' addresses {machines}"))
            });
        match met {
            None => return Ok(range),
            Some(met) => why.push(met),
        }
    }
    Err(why)
}

/// A single node's host: its own address, the file's, and the range its nodes take their own addresses from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OneHost {
    pub(crate) host: Ipv4Addr,
    pub(crate) range: Prefix,
}

impl OneHost {
    fn nth(self, n: u32) -> Ipv4Addr {
        Ipv4Addr::from(self.range.first + n)
    }

    /// The worker's own address: the range's first, on the host's end of the pair.
    pub(crate) fn worker(self) -> Ipv4Addr {
        self.nth(1)
    }

    /// The ingress node's own address: the range's second, at the far end, set apart.
    pub(crate) fn ingress(self) -> Ipv4Addr {
        self.nth(2)
    }

    /// The control node's own address: the range's third, on the host's end of the pair.
    pub(crate) fn control(self) -> Ipv4Addr {
        self.nth(3)
    }
}

/// The host's one address a single node's file says: every node's `at` as written, which must be one IPv4 address.
pub(crate) fn host_address(spec: &ClusterSpec) -> Result<Ipv4Addr> {
    let said: Vec<(&str, String)> = spec
        .control
        .iter()
        .map(|node| (node.name.as_str(), node.at.clone()))
        .chain(
            spec.worker
                .iter()
                .map(|node| (node.name.as_str(), node.at.to_string())),
        )
        .chain(
            spec.ingress
                .iter()
                .map(|node| (node.name.as_str(), node.at.clone())),
        )
        .collect();
    let Some((_, first)) = said.first() else {
        bail!("a cluster file with no node is no single node");
    };
    if let Some((name, other)) = said.iter().find(|(_, at)| at != first) {
        bail!(
            "the nodes of this file are all on one host but do not say one address: '{}' says {first} and '{name}' says {other}; a single node says the host's own address once, as cluster.at, and the installer gives each node an address of its own",
            said[0].0
        );
    }
    first.parse().with_context(|| {
        format!("a single node's address, {first}, is not an IPv4 address: it is the host's own")
    })
}

/// Puts each node of a single node at its own address on the host, listening there; and the control node's API,
/// unless the file says where, at the host's own address too, so that it is reached from another computer.
pub(crate) fn place(spec: &mut ClusterSpec, one: OneHost) {
    for node in &mut spec.control {
        node.at = one.control().to_string();
        node.listen = Some(one.control().into());
        node.api_listen
            .get_or_insert(SocketAddr::new(one.host.into(), virtax_control_api::PORT));
    }
    for node in &mut spec.worker {
        node.at = one.worker();
        node.listen = Some(one.worker().into());
    }
    for node in &mut spec.ingress {
        node.at = one.ingress().to_string();
        node.listen = Some(one.ingress().into());
    }
}

/// The nodes of the file, how each is reached: kind, name, ssh.
fn nodes(spec: &ClusterSpec) -> Vec<(&'static str, &str, &str)> {
    spec.control
        .iter()
        .map(|node| ("control", node.name.as_str(), node.ssh.as_str()))
        .chain(
            spec.worker
                .iter()
                .map(|node| ("worker", node.name.as_str(), node.ssh.as_str())),
        )
        .chain(
            spec.ingress
                .iter()
                .map(|node| ("ingress", node.name.as_str(), node.ssh.as_str())),
        )
        .collect()
}

/// Whether the nodes, by the machine id each one's host says, are all on one host (more than one node).
pub(crate) fn all_on_one(ids: &[String]) -> bool {
    ids.len() > 1 && !ids[0].trim().is_empty() && ids.iter().all(|id| id.trim() == ids[0].trim())
}

/// Asks each node's host for its machine id; when every node is on one host, asks that host for its addresses
/// and routes and picks the range its nodes take their own addresses from, or refuses the host, naming each
/// range and what it meets.
pub(crate) async fn look(spec: &ClusterSpec) -> Result<Option<OneHost>> {
    let nodes = nodes(spec);
    if nodes.len() < 2 {
        return Ok(None);
    }
    let mut ids = Vec::new();
    for (kind, name, ssh) in &nodes {
        let said = crate::ssh::run(ssh, "cat /etc/machine-id")
            .await
            .with_context(|| format!("failed to ask {kind} '{name}' ({ssh}) which host it is"))?;
        ids.push(said.stdout);
    }
    if !all_on_one(&ids) {
        return Ok(None);
    }
    let host = host_address(spec)?;
    let (_, _, ssh) = nodes[0];
    let said = crate::ssh::run(
        ssh,
        "ip -o -4 addr show && echo --- && ip -4 route show table all",
    )
    .await
    .with_context(|| format!("failed to read the addresses and routes of the host at {ssh}"))?;
    let addresses = spec
        .cluster
        .addresses
        .as_deref()
        .unwrap_or(MACHINE_ADDRESSES);
    let machines = Prefix::parse(addresses).with_context(|| {
        format!("cluster.addresses ({addresses:?}) is not a block of IPv4 addresses")
    })?;
    match pick(&seen(&said.stdout), machines) {
        Ok(range) => Ok(Some(OneHost { host, range })),
        Err(why) => bail!(
            "the host at {ssh} has no range free for its nodes' own addresses, so it cannot be a single node:\n  {}",
            why.join("\n  ")
        ),
    }
}
