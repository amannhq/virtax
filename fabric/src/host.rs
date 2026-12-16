use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::Ipv4Addr;
use std::path::Path;

use aya::maps::lpm_trie::{Key, LpmTrie};
use aya::maps::{MapData, MapError};
use ipnet::Ipv4Net;
use netlink_packet_core::{NLM_F_ACK, NLM_F_CREATE, NLM_F_DUMP, NLM_F_REPLACE};
use netlink_packet_route::route::{
    RouteAddress, RouteAttribute, RouteMessage, RouteNextHop, RouteProtocol, RouteScope, RouteType,
    RouteVia,
};
use netlink_packet_route::{AddressFamily, RouteNetlinkMessage};
use virtax_fabric_maps::{LEARNED, MOST_WAYS, Reached, Way, Ways};

use crate::config::EndpointAddress;
use crate::netlink::Netlink;
use crate::reconcile::{Learned, Table};
use crate::rib::{Hops, Reaching};
use crate::wire::{RouterAddress, Vni};

pub const PROTOCOL: u8 = 158;
// A replace matches destination, TOS and metric but not protocol: a metric of our
// own keeps an operator's route to the same block from being overwritten.
pub const METRIC: u32 = 1580;
const MAIN: u8 = 254;

pub struct KernelTable {
    netlink: Netlink,
    source: EndpointAddress,
}

impl KernelTable {
    /// # Errors
    ///
    /// When the kernel refuses a routing netlink socket.
    pub fn open(source: EndpointAddress) -> io::Result<Self> {
        Ok(Self {
            netlink: Netlink::open()?,
            source,
        })
    }

    fn message(block: Ipv4Net) -> RouteMessage {
        let mut message = RouteMessage::default();
        message.header.address_family = AddressFamily::Inet;
        message.header.destination_prefix_length = block.prefix_len();
        message.header.table = MAIN;
        message.header.protocol = RouteProtocol::Other(PROTOCOL);
        message.header.scope = RouteScope::Universe;
        message.header.kind = RouteType::Unicast;
        message
            .attributes
            .push(RouteAttribute::Destination(RouteAddress::Inet(
                block.network(),
            )));
        message.attributes.push(RouteAttribute::Priority(METRIC));
        message
    }
}

fn is_ours(route: &RouteMessage) -> bool {
    route.header.protocol == RouteProtocol::Other(PROTOCOL)
        && route.header.table == MAIN
        && route
            .attributes
            .iter()
            .any(|attribute| matches!(attribute, RouteAttribute::Priority(METRIC)))
}

fn hops_of(route: &RouteMessage) -> Hops {
    let mut hops = Hops::new();
    let mut index = None;
    let mut via = None;
    for attribute in &route.attributes {
        match attribute {
            RouteAttribute::Oif(oif) => index = Some(*oif),
            RouteAttribute::Via(RouteVia::Inet6(address)) => via = Some(*address),
            RouteAttribute::MultiPath(next_hops) => {
                for next_hop in next_hops {
                    let address =
                        next_hop
                            .attributes
                            .iter()
                            .find_map(|attribute| match attribute {
                                RouteAttribute::Via(RouteVia::Inet6(address)) => Some(*address),
                                _ => None,
                            });
                    if let Some(address) = address {
                        hops.insert((next_hop.interface_index, address));
                    }
                }
            }
            _ => {}
        }
    }
    if let (Some(index), Some(via)) = (index, via) {
        hops.insert((index, via));
    }
    hops
}

fn destination(route: &RouteMessage) -> Option<Ipv4Net> {
    let address = route
        .attributes
        .iter()
        .find_map(|attribute| match attribute {
            RouteAttribute::Destination(RouteAddress::Inet(address)) => Some(*address),
            _ => None,
        })?;
    Ipv4Net::new(address, route.header.destination_prefix_length).ok()
}

impl Table for KernelTable {
    fn read(&mut self) -> io::Result<BTreeMap<Ipv4Net, Hops>> {
        let mut request = RouteMessage::default();
        request.header.address_family = AddressFamily::Inet;
        let answers = self
            .netlink
            .call(RouteNetlinkMessage::GetRoute(request), NLM_F_DUMP)?;
        Ok(answers
            .into_iter()
            .filter_map(|answer| match answer {
                RouteNetlinkMessage::NewRoute(route) if is_ours(&route) => {
                    Some((destination(&route)?, hops_of(&route)))
                }
                _ => None,
            })
            .collect())
    }

    fn put(&mut self, block: Ipv4Net, hops: &Hops) -> io::Result<()> {
        let mut message = Self::message(block);
        message
            .attributes
            .push(RouteAttribute::PrefSource(RouteAddress::Inet(
                self.source.get(),
            )));
        message.attributes.push(RouteAttribute::MultiPath(
            hops.iter()
                .map(|(index, address)| {
                    let mut next_hop = RouteNextHop::default();
                    next_hop.interface_index = *index;
                    next_hop
                        .attributes
                        .push(RouteAttribute::Via(RouteVia::Inet6(*address)));
                    next_hop
                })
                .collect(),
        ));
        self.netlink
            .call(
                RouteNetlinkMessage::NewRoute(message),
                NLM_F_ACK | NLM_F_CREATE | NLM_F_REPLACE,
            )
            .map(drop)
    }

    fn take(&mut self, block: Ipv4Net) -> io::Result<()> {
        match self.netlink.call(
            RouteNetlinkMessage::DelRoute(Self::message(block)),
            NLM_F_ACK,
        ) {
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(()),
            other => other.map(drop),
        }
    }
}

pub struct LearnedMap {
    map: LpmTrie<MapData, Reached, Ways>,
}

fn not_open(error: MapError) -> io::Error {
    io::Error::other(error)
}

impl LearnedMap {
    /// # Errors
    ///
    /// When the map is not pinned there yet, or is not of its shape.
    pub fn open(pins: &Path) -> io::Result<Self> {
        let data = MapData::from_pin(pins.join(LEARNED)).map_err(not_open)?;
        let map = LpmTrie::try_from(aya::maps::Map::LpmTrie(data)).map_err(not_open)?;
        Ok(Self { map })
    }
}

fn key(vni: Vni, block: Ipv4Net) -> Key<Reached> {
    Key::new(
        32 + u32::from(block.prefix_len()),
        Reached {
            vni: vni.get(),
            address: block.network().octets(),
        },
    )
}

fn ways_of(reaching: &BTreeSet<Reaching>) -> Ways {
    let mut ways = Ways::default();
    for (slot, reaching) in ways.ways.iter_mut().zip(reaching.iter().take(MOST_WAYS)) {
        *slot = Way {
            endpoint: reaching.endpoint.octets(),
            router: reaching.router.octets(),
            _pad: [0; 2],
        };
    }
    ways.count = u32::try_from(reaching.len().min(MOST_WAYS)).unwrap_or(0);
    ways
}

impl Learned for LearnedMap {
    fn read(&mut self) -> io::Result<BTreeMap<(Vni, Ipv4Net), BTreeSet<Reaching>>> {
        let mut read = BTreeMap::new();
        for entry in self.map.iter() {
            let (key, ways) = entry.map_err(not_open)?;
            let data = key.data();
            let (Ok(vni), Ok(block)) = (
                Vni::new(data.vni),
                Ipv4Net::new(
                    Ipv4Addr::from(data.address),
                    u8::try_from(key.prefix_len().saturating_sub(32)).unwrap_or(32),
                ),
            ) else {
                continue;
            };
            let count = usize::try_from(ways.count).unwrap_or(0).min(MOST_WAYS);
            let reaching = ways.ways[..count]
                .iter()
                .map(|way| Reaching {
                    endpoint: Ipv4Addr::from(way.endpoint),
                    router: RouterAddress::new(way.router),
                })
                .collect();
            read.insert((vni, block), reaching);
        }
        Ok(read)
    }

    fn put(
        &mut self,
        (vni, block): (Vni, Ipv4Net),
        reaching: &BTreeSet<Reaching>,
    ) -> io::Result<()> {
        self.map
            .insert(&key(vni, block), &ways_of(reaching), 0)
            .map_err(not_open)
    }

    fn take(&mut self, (vni, block): (Vni, Ipv4Net)) -> io::Result<()> {
        match self.map.remove(&key(vni, block)) {
            Err(MapError::KeyNotFound) | Ok(()) => Ok(()),
            Err(error) => Err(not_open(error)),
        }
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
