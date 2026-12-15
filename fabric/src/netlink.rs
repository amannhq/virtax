use std::io;
use std::net::Ipv6Addr;

use netlink_packet_core::{
    NLM_F_DUMP, NLM_F_REQUEST, NetlinkHeader, NetlinkMessage, NetlinkPayload,
};
use netlink_packet_route::link::{LinkFlags, LinkMessage};
use netlink_packet_route::neighbour::{
    NeighbourAddress, NeighbourAttribute, NeighbourFlags, NeighbourMessage, NeighbourState,
};
use netlink_packet_route::{AddressFamily, RouteNetlinkMessage};
use netlink_sys::protocols::NETLINK_ROUTE;
use netlink_sys::{Socket, SocketAddr};

const LINKS_GROUP: u32 = 1;

pub struct Netlink {
    socket: Socket,
    sequence: u32,
}

impl Netlink {
    /// # Errors
    ///
    /// When the kernel refuses a routing netlink socket.
    pub fn open() -> io::Result<Self> {
        let mut socket = Socket::new(NETLINK_ROUTE)?;
        socket.bind_auto()?;
        socket.connect(&SocketAddr::new(0, 0))?;
        Ok(Self {
            socket,
            sequence: 0,
        })
    }

    /// # Errors
    ///
    /// When the kernel refuses the request or its answer cannot be read.
    pub fn call(
        &mut self,
        message: RouteNetlinkMessage,
        flags: u16,
    ) -> io::Result<Vec<RouteNetlinkMessage>> {
        self.sequence = self.sequence.wrapping_add(1);
        let mut header = NetlinkHeader::default();
        header.flags = NLM_F_REQUEST | flags;
        header.sequence_number = self.sequence;
        let mut request = NetlinkMessage::new(header, NetlinkPayload::from(message));
        request.finalize();
        let mut buffer = vec![0; request.buffer_len()];
        request.serialize(&mut buffer);
        self.socket.send(&buffer, 0)?;
        let dump = flags & NLM_F_DUMP == NLM_F_DUMP;
        let mut answers = Vec::new();
        loop {
            let (received, _) = self.socket.recv_from_full()?;
            let mut offset = 0;
            while offset < received.len() {
                let answer =
                    NetlinkMessage::<RouteNetlinkMessage>::deserialize(&received[offset..])
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                let length = usize::try_from(answer.header.length)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                offset += length.max(1).next_multiple_of(4);
                if answer.header.sequence_number != self.sequence {
                    continue;
                }
                match answer.payload {
                    NetlinkPayload::Error(error) => {
                        return match error.code {
                            None => Ok(answers),
                            Some(_) => Err(error.to_io()),
                        };
                    }
                    NetlinkPayload::Done(_) if dump => return Ok(answers),
                    NetlinkPayload::InnerMessage(inner) => answers.push(inner),
                    _ => {}
                }
            }
        }
    }

    /// # Errors
    ///
    /// When the neighbour table cannot be read.
    pub fn routers_on(&mut self, index: u32) -> io::Result<Vec<Router>> {
        let mut request = NeighbourMessage::default();
        request.header.family = AddressFamily::Inet6;
        request.header.ifindex = index;
        let answers = self.call(RouteNetlinkMessage::GetNeighbour(request), NLM_F_DUMP)?;
        Ok(answers
            .into_iter()
            .filter_map(|answer| match answer {
                RouteNetlinkMessage::NewNeighbour(neighbour) => router(&neighbour, index),
                _ => None,
            })
            .collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Router {
    pub address: Ipv6Addr,
    pub reachable: bool,
}

fn router(neighbour: &NeighbourMessage, index: u32) -> Option<Router> {
    if neighbour.header.ifindex != index || !neighbour.header.flags.contains(NeighbourFlags::Router)
    {
        return None;
    }
    neighbour
        .attributes
        .iter()
        .find_map(|attribute| match attribute {
            NeighbourAttribute::Destination(NeighbourAddress::Inet6(address)) => Some(Router {
                address: *address,
                reachable: neighbour.header.state == NeighbourState::Reachable,
            }),
            _ => None,
        })
}

#[must_use]
pub fn switch_among(routers: &[Router], own: Ipv6Addr) -> Option<Ipv6Addr> {
    let mut found: Vec<&Router> = routers
        .iter()
        .filter(|router| router.address != own && router.address.is_unicast_link_local())
        .collect();
    found.sort_by_key(|router| !router.reachable);
    found.first().map(|router| router.address)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Carrier {
    pub index: u32,
    pub up: bool,
}

#[must_use]
pub fn carrier_of(link: &LinkMessage) -> Carrier {
    let flags = link.header.flags;
    Carrier {
        index: link.header.index,
        up: flags.contains(LinkFlags::Up) && flags.contains(LinkFlags::LowerUp),
    }
}

/// # Errors
///
/// When the kernel refuses to tell the links' changes.
pub fn watch_links(
    send: impl Fn(Carrier) + Send + 'static,
) -> io::Result<std::thread::JoinHandle<()>> {
    let mut socket = Socket::new(NETLINK_ROUTE)?;
    socket.bind_auto()?;
    socket.add_membership(LINKS_GROUP)?;
    Ok(std::thread::spawn(move || {
        loop {
            let Ok((received, _)) = socket.recv_from_full() else {
                continue;
            };
            let mut offset = 0;
            while offset < received.len() {
                let Ok(message) =
                    NetlinkMessage::<RouteNetlinkMessage>::deserialize(&received[offset..])
                else {
                    break;
                };
                let length = usize::try_from(message.header.length).unwrap_or(received.len());
                offset += length.max(1).next_multiple_of(4);
                if let NetlinkPayload::InnerMessage(RouteNetlinkMessage::NewLink(link)) =
                    message.payload
                {
                    send(carrier_of(&link));
                }
            }
        }
    }))
}

#[cfg(test)]
#[path = "netlink_tests.rs"]
mod tests;
