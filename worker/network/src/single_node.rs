//! A single node's host: the ingress node in a network namespace of its own
//! behind a veth, the host's public address its range. Two programs of the
//! host's hand across what arrives for a port the ingress node has, and send
//! out what it answers; the set of those ports is a pinned map the ingress
//! node keeps from inside its namespace.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use aya::maps::{Array, HashMap, MapData, MapError};
use aya::programs::tc::TcAttachType;
use aya::{Ebpf, EbpfError, EbpfLoader};
use tracing::{info, warn};
use virtax_network_maps::{Hardware, SingleNodeConfig, names, protocol, single_node_port};

use crate::network::{Hook, Order, Program, attach, classifier};
use crate::{Error, Transport, system};

pub fn single_node_programs() -> &'static [u8] {
    aya::include_bytes_aligned!(concat!(env!("OUT_DIR"), "/virtax-single-node-ebpf"))
}

/// Where the host's side is: its pin directory, the public address, the
/// card it arrives on, the host's end of the veth and the hardware address
/// of the ingress node's end.
#[derive(Debug, Clone)]
pub struct SingleNodeSide {
    pub pins: PathBuf,
    pub address: Ipv4Addr,
    pub card: String,
    pub veth: String,
    pub peer: Hardware,
}

const TO_THE_INGRESS: &str = "to_the_ingress";
const FROM_THE_INGRESS: &str = "from_the_ingress";

/// Loads the host's two programs over the maps pinned under the side's
/// directory, tells them the side, and attaches them, first, on the card's
/// ingress and on the veth's: a program already pinned on that device is
/// replaced in its link, so the set of ports and the hand-over stay through
/// a run again. A map of another layout, from another build, is made anew.
pub fn hand_across(side: &SingleNodeSide) -> Result<(), Error> {
    std::fs::create_dir_all(&side.pins).map_err(|source| Error::File {
        action: "making",
        path: side.pins.clone(),
        source,
    })?;
    if !system::is_bpf(&side.pins)? {
        return Err(Error::NotBpf(side.pins.clone()));
    }
    let card = system::index(&side.card).ok_or_else(|| Error::NoDevice(side.card.clone()))?;
    let veth = system::index(&side.veth).ok_or_else(|| Error::NoDevice(side.veth.clone()))?;
    let mut ebpf = load(&side.pins)?;
    for program in [Program::ToTheIngress, Program::FromTheIngress] {
        classifier(&mut ebpf, program)?
            .load()
            .map_err(|source| Error::Program {
                name: program.name(),
                source,
            })?;
    }
    let config = SingleNodeConfig {
        address: side.address.octets(),
        veth,
        card,
        peer: side.peer,
        _pad: [0; 2],
    };
    let map = ebpf
        .map_mut(names::SINGLE_NODE_CONFIG)
        .ok_or(Error::NoMap(names::SINGLE_NODE_CONFIG))?;
    Array::<_, SingleNodeConfig>::try_from(map)
        .and_then(|mut array| array.set(0, &config, 0))
        .map_err(|source| Error::Map {
            name: names::SINGLE_NODE_CONFIG,
            source,
        })?;
    attach(
        &mut ebpf,
        Program::ToTheIngress,
        Hook::new(card, TcAttachType::Ingress, Order::First),
        &side.pins.join(TO_THE_INGRESS),
    )?;
    attach(
        &mut ebpf,
        Program::FromTheIngress,
        Hook::new(veth, TcAttachType::Ingress, Order::First),
        &side.pins.join(FROM_THE_INGRESS),
    )?;
    info!(
        address = %side.address,
        card = side.card,
        veth = side.veth,
        "the host hands the ingress node's ports across"
    );
    Ok(())
}

fn load(pins: &Path) -> Result<Ebpf, Error> {
    let mut replaced = Vec::new();
    loop {
        match EbpfLoader::new()
            .default_map_pin_directory(pins)
            .load(single_node_programs())
        {
            Ok(ebpf) => return Ok(ebpf),
            Err(EbpfError::MapError(MapError::IncompatiblePinnedMap { name, .. }))
                if !replaced.contains(&name) =>
            {
                warn!(
                    map = name,
                    "a pinned map of the host's of another layout: made anew"
                );
                let path = pins.join(&name);
                std::fs::remove_file(&path).map_err(|source| Error::File {
                    action: "unpinning",
                    path,
                    source,
                })?;
                replaced.push(name);
            }
            Err(source) => return Err(Error::Load(source)),
        }
    }
}

/// Takes the host's side away: its two programs off the card and the veth,
/// and its pins, the set of ports with them.
pub fn take_back(pins: &Path) -> Result<(), Error> {
    for name in [TO_THE_INGRESS, FROM_THE_INGRESS] {
        system::detach(&pins.join(name))?;
    }
    match std::fs::remove_dir_all(pins) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(Error::File {
                action: "removing",
                path: pins.to_owned(),
                source,
            });
        }
    }
    info!(pins = %pins.display(), "the host's side is taken away");
    Ok(())
}

/// The ports the host hands across, as the ingress node keeps them.
pub struct SingleNodePorts(HashMap<MapData, u32, u8>);

impl SingleNodePorts {
    /// The set pinned under `pins` by the host's side.
    pub fn open(pins: &Path) -> Result<Self, Error> {
        let path = pins.join(names::SINGLE_NODE_PORTS);
        let map = MapData::from_pin(&path).map_err(|source| Error::Map {
            name: names::SINGLE_NODE_PORTS,
            source,
        })?;
        HashMap::try_from(aya::maps::Map::HashMap(map))
            .map(Self)
            .map_err(|source| Error::Map {
                name: names::SINGLE_NODE_PORTS,
                source,
            })
    }

    /// Makes the set exactly `wanted`: what is missing is added, what is no
    /// longer wanted taken out. Says how many of each.
    pub fn keep(&mut self, wanted: &[(Transport, u16)]) -> Result<(usize, usize), Error> {
        let failed = |source| Error::Map {
            name: names::SINGLE_NODE_PORTS,
            source,
        };
        let wanted: BTreeSet<u32> = wanted
            .iter()
            .map(|(transport, port)| {
                single_node_port(
                    match transport {
                        Transport::Tcp => protocol::TCP,
                        Transport::Udp => protocol::UDP,
                    },
                    *port,
                )
            })
            .collect();
        let held: BTreeSet<u32> = self.0.keys().collect::<Result<_, _>>().map_err(failed)?;
        let mut added = 0;
        for key in wanted.difference(&held) {
            self.0.insert(key, &1, 0).map_err(failed)?;
            added += 1;
        }
        let mut removed = 0;
        for key in held.difference(&wanted) {
            match self.0.remove(key) {
                Ok(()) | Err(MapError::KeyNotFound) => removed += 1,
                Err(source) => return Err(failed(source)),
            }
        }
        Ok((added, removed))
    }
}

/// A span of ports as a flag gives it: `30000-32767`, or one port.
pub fn port_span(text: &str) -> Option<std::ops::RangeInclusive<u16>> {
    let (low, high) = text.split_once('-').unwrap_or((text, text));
    let low: u16 = low.trim().parse().ok()?;
    let high: u16 = high.trim().parse().ok()?;
    (low != 0 && low <= high).then_some(low..=high)
}

/// Below this many source ports a masquerade's span limits how many flows
/// the machines behind it can open at once to any one destination.
pub const NARROW_SOURCE_SPAN: u32 = 4096;

/// The span a masquerade on an address whose ports `given` are a range's
/// takes its source ports from: the widest outside them, said when narrow.
pub fn masquerade_span(
    given: &[std::ops::RangeInclusive<u16>],
) -> Option<std::ops::RangeInclusive<u16>> {
    let span = widest_outside(given)?;
    let width = u32::from(*span.end()) - u32::from(*span.start()) + 1;
    if width < NARROW_SOURCE_SPAN {
        tracing::warn!(
            low = span.start(),
            high = span.end(),
            width,
            "the range leaves the masquerade few source ports: the machines can open no more than this many flows at once to any one destination"
        );
    }
    Some(span)
}

/// The widest span of ports from 1024 up that meets none of `given`: where a
/// masquerade on the public address takes its source ports, so that what it
/// opens is never answered on a port the range gives out. None when the
/// range leaves no port above 1023.
pub fn widest_outside(
    given: &[std::ops::RangeInclusive<u16>],
) -> Option<std::ops::RangeInclusive<u16>> {
    let mut taken: Vec<(u32, u32)> = given
        .iter()
        .map(|span| (u32::from(*span.start()), u32::from(*span.end())))
        .collect();
    taken.sort_unstable();
    let mut best: Option<(u32, u32)> = None;
    let mut from = 1024_u32;
    let mut consider = |start: u32, end: u32| {
        if start <= end && best.is_none_or(|(low, high)| end - start > high - low) {
            best = Some((start, end));
        }
    };
    for (start, end) in taken {
        if end < from {
            continue;
        }
        if start > from {
            consider(from, start - 1);
        }
        from = from.max(end + 1);
    }
    consider(from, 65_535);
    best.map(|(start, end)| {
        u16::try_from(start).unwrap_or(u16::MAX)..=u16::try_from(end).unwrap_or(u16::MAX)
    })
}

#[cfg(test)]
mod tests {
    use super::widest_outside;

    #[test]
    #[expect(
        clippy::single_range_in_vec_init,
        reason = "each list holds the range's spans, one span or more"
    )]
    fn the_widest_span_outside_the_ranges_ports_is_taken() {
        assert_eq!(widest_outside(&[]), Some(1024..=65_535));
        assert_eq!(widest_outside(&[30_000..=32_767]), Some(32_768..=65_535));
        assert_eq!(widest_outside(&[40_000..=65_535]), Some(1024..=39_999));
        assert_eq!(
            widest_outside(&[10_000..=20_000, 50_000..=60_000]),
            Some(20_001..=49_999)
        );
        assert_eq!(widest_outside(&[80..=80, 443..=443]), Some(1024..=65_535));
        assert_eq!(widest_outside(&[1..=65_535]), None);
    }
}
