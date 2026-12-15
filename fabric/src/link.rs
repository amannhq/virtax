use std::collections::BTreeMap;
use std::io::{self, IoSliceMut};
use std::mem::MaybeUninit;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV6};
use std::num::NonZeroU32;
use std::os::fd::AsRawFd;
use std::time::Duration;

use crate::codec::Message;
use nix::sys::socket::{ControlMessageOwned, MsgFlags, SockaddrIn6, recvmsg, setsockopt, sockopt};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::net::{TcpListener, TcpSocket, UdpSocket};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, sleep_until, timeout};

use crate::bfd::{self, Bfd};
use crate::config::Link;
use crate::netlink::{Netlink, switch_among};
use crate::session::{
    self, Agreed, Command, Ended, Event, Session, Settings, keeps_the_one_it_opened,
};
use crate::wire::Heard;

const BGP_PORT: u16 = 179;
const DISCRIMINATOR: u32 = 0x5600_0000;
const ONLY_THIS_LINK: i32 = 255;
const EVENTS_WAITING: usize = 64;
const ADVERTISE_EVERY: Duration = Duration::from_secs(5);
const TRY_EVERY: Duration = Duration::from_secs(1);
const CONNECT_PATIENCE: Duration = Duration::from_secs(3);
const ROUTER_ADVERTISEMENT: u8 = 134;
const ALL_NODES: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1);

#[must_use]
pub fn advertisement(hardware: [u8; 6]) -> [u8; 24] {
    let mut packet = [0u8; 24];
    packet[0] = ROUTER_ADVERTISEMENT;
    packet[4] = 64;
    packet[16] = 1;
    packet[17] = 1;
    packet[18..24].copy_from_slice(&hardware);
    packet
}

#[must_use]
pub fn advertised_by(packet: &[u8], from: Ipv6Addr, own: Ipv6Addr) -> Option<Ipv6Addr> {
    let is_advertisement = packet.first() == Some(&ROUTER_ADVERTISEMENT) && packet.len() >= 16;
    (is_advertisement && from != own && from.is_unicast_link_local()).then_some(from)
}

#[must_use]
pub fn link_local_in(if_inet6: &str, link: &Link) -> Option<Ipv6Addr> {
    if_inet6.lines().find_map(|line| {
        let [address, _, _, scope, _, name] = line.split_whitespace().collect::<Vec<_>>()[..]
        else {
            return None;
        };
        if name != link.as_str() || scope != "20" || address.len() != 32 {
            return None;
        }
        u128::from_str_radix(address, 16).ok().map(Ipv6Addr::from)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opened {
    ByUs,
    ByThem,
}

#[derive(Debug)]
struct Connection {
    opened: Opened,
    agreed: Option<Ipv4Addr>,
}

#[derive(Debug)]
pub struct Connections {
    own_id: Ipv4Addr,
    open: BTreeMap<u64, Connection>,
    session: Option<u64>,
}

impl Connections {
    #[must_use]
    pub const fn new(own_id: Ipv4Addr) -> Self {
        Self {
            own_id,
            open: BTreeMap::new(),
            session: None,
        }
    }

    pub fn add(&mut self, id: u64, opened: Opened) {
        self.open.insert(
            id,
            Connection {
                opened,
                agreed: None,
            },
        );
    }

    #[must_use]
    pub fn opened(&self, opened: Opened) -> bool {
        self.open
            .values()
            .any(|connection| connection.opened == opened)
    }

    pub fn agreed(&mut self, id: u64, peer: Ipv4Addr) -> Vec<u64> {
        let Some(connection) = self.open.get_mut(&id) else {
            return vec![];
        };
        connection.agreed = Some(peer);
        let opened = connection.opened;
        if self.session.is_some_and(|session| session != id) {
            return vec![id];
        }
        let staying = if keeps_the_one_it_opened(self.own_id, peer) {
            Opened::ByUs
        } else {
            Opened::ByThem
        };
        let mut losers: Vec<u64> = self
            .open
            .iter()
            .filter(|(other, _)| **other != id)
            .map(
                |(other, connection)| match (connection.opened == opened, opened == staying) {
                    (true, _) => id.max(*other),
                    (false, true) => *other,
                    (false, false) => id,
                },
            )
            .collect();
        losers.sort_unstable();
        losers.dedup();
        losers
    }

    pub fn up(&mut self, id: u64) -> Vec<u64> {
        self.session = Some(id);
        self.open
            .keys()
            .copied()
            .filter(|other| *other != id)
            .collect()
    }

    pub fn ended(&mut self, id: u64) -> bool {
        self.open.remove(&id);
        let was = self.session == Some(id);
        if was {
            self.session = None;
        }
        was
    }

    #[must_use]
    pub const fn session(&self) -> Option<u64> {
        self.session
    }

    #[must_use]
    pub fn any(&self) -> bool {
        !self.open.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkEvent {
    Up { agreed: Agreed, own: Ipv6Addr },
    Heard(Heard),
    Refresh,
    Down(Ended),
    Carrier(bool),
    Checked(bfd::Change),
}

#[derive(Debug)]
pub enum Carried {
    Send(Vec<Message>),
    Carrier(bool),
}

struct Where {
    index: u32,
    own: Ipv6Addr,
    hardware: [u8; 6],
}

fn where_is(link: &Link) -> io::Result<Where> {
    let read = |what: &str| std::fs::read_to_string(format!("/sys/class/net/{link}/{what}"));
    let index = read("ifindex")?
        .trim()
        .parse()
        .map_err(|_| io::Error::other("no index"))?;
    let mut hardware = [0u8; 6];
    for (byte, part) in hardware.iter_mut().zip(read("address")?.trim().split(':')) {
        *byte =
            u8::from_str_radix(part, 16).map_err(|_| io::Error::other("no hardware address"))?;
    }
    let own = link_local_in(&std::fs::read_to_string("/proc/net/if_inet6")?, link)
        .ok_or_else(|| io::Error::other("no link-local address"))?;
    Ok(Where {
        index,
        own,
        hardware,
    })
}

fn advertising(link: &Link, index: u32) -> io::Result<AsyncFd<Socket>> {
    let socket = Socket::new(Domain::IPV6, Type::RAW, Some(Protocol::ICMPV6))?;
    socket.bind_device(Some(link.as_str().as_bytes()))?;
    socket.set_multicast_hops_v6(255)?;
    socket.set_multicast_if_v6(index)?;
    socket.set_nonblocking(true)?;
    // SAFETY: the socket owns its descriptor and the AsyncFd owns the socket,
    // so the descriptor stays open and the same for the AsyncFd's whole life.
    unsafe { AsyncFd::register(socket) }.map_err(io::Error::from)
}

async fn heard_advertisement(
    socket: &AsyncFd<Socket>,
    own: Ipv6Addr,
) -> io::Result<Option<Ipv6Addr>> {
    let mut guard = socket.readable().await?;
    let mut buffer = [MaybeUninit::<u8>::uninit(); 512];
    match guard.try_io(|socket| socket.get_ref().recv_from(&mut buffer)) {
        Ok(Ok((length, from))) => {
            // SAFETY: recv_from wrote the first `length` bytes of the buffer.
            let packet: Vec<u8> = buffer[..length]
                .iter()
                .map(|byte| unsafe { byte.assume_init() })
                .collect();
            Ok(from
                .as_socket_ipv6()
                .and_then(|from| advertised_by(&packet, *from.ip(), own)))
        }
        Ok(Err(error)) => Err(error),
        Err(_would_block) => Ok(None),
    }
}

struct Checking {
    bfd: Bfd,
    receive: UdpSocket,
    send: UdpSocket,
    to: SocketAddrV6,
    next_send: Option<Instant>,
}

fn hearing_hops(socket: &UdpSocket) -> io::Result<()> {
    setsockopt(socket, sockopt::Ipv6RecvHopLimit, &true).map_err(io::Error::from)
}

#[derive(Debug, PartialEq, Eq)]
struct Received {
    length: usize,
    from: Option<SocketAddrV6>,
    hops: Option<i32>,
}

impl Received {
    fn came_over_this_link(&self) -> bool {
        self.hops == Some(ONLY_THIS_LINK)
    }
}

async fn receive(socket: &UdpSocket, buffer: &mut [u8]) -> io::Result<Received> {
    loop {
        socket.readable().await?;
        let read = socket.try_io(Interest::READABLE, || {
            let mut space = nix::cmsg_space!(nix::libc::c_int);
            let mut parts = [IoSliceMut::new(buffer)];
            let message = recvmsg::<SockaddrIn6>(
                socket.as_raw_fd(),
                &mut parts,
                Some(&mut space),
                MsgFlags::MSG_DONTWAIT,
            )
            .map_err(io::Error::from)?;
            let hops =
                message
                    .cmsgs()
                    .map_err(io::Error::from)?
                    .find_map(|control| match control {
                        ControlMessageOwned::Ipv6HopLimit(hops) => Some(hops),
                        _ => None,
                    });
            Ok(Received {
                length: message.bytes,
                from: message.address.map(SocketAddrV6::from),
                hops,
            })
        });
        match read {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            read => return read,
        }
    }
}

async fn checking(at: &Where, switch: Ipv6Addr) -> io::Result<Checking> {
    let receive = UdpSocket::bind(SocketAddrV6::new(at.own, bfd::PORT, 0, at.index)).await?;
    hearing_hops(&receive)?;
    let source = 49152 + u16::try_from(at.index % 16384).unwrap_or(0);
    let send = UdpSocket::bind(SocketAddrV6::new(at.own, source, 0, at.index)).await?;
    socket2::SockRef::from(&send).set_unicast_hops_v6(255)?;
    Ok(Checking {
        bfd: Bfd::new(NonZeroU32::new(DISCRIMINATOR | at.index).unwrap_or(NonZeroU32::MIN)),
        receive,
        send,
        to: SocketAddrV6::new(switch, bfd::PORT, 0, at.index),
        next_send: Some(Instant::now()),
    })
}

fn jittered(interval: Duration) -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.subsec_nanos())
        .unwrap_or(0);
    interval * (75 + nanos % 26) / 100
}

type Spawned = (u64, Ended);

struct Running {
    commands: BTreeMap<u64, mpsc::UnboundedSender<Command>>,
    tasks: JoinSet<Spawned>,
    events: mpsc::Sender<(u64, Event)>,
    next: u64,
}

impl Running {
    fn start<S>(&mut self, io: S, settings: Settings) -> u64
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + 'static,
    {
        self.next += 1;
        let id = self.next;
        let (commands, commands_in) = mpsc::unbounded_channel();
        let (events_out, mut events_in) = mpsc::channel(EVENTS_WAITING);
        let tagged = self.events.clone();
        tokio::spawn(async move {
            while let Some(event) = events_in.recv().await {
                if tagged.send((id, event)).await.is_err() {
                    break;
                }
            }
        });
        self.commands.insert(id, commands);
        self.tasks.spawn(async move {
            (
                id,
                session::drive(io, Session::new(settings), commands_in, events_out).await,
            )
        });
        id
    }

    fn tell(&self, id: u64, command: Command) {
        if let Some(commands) = self.commands.get(&id) {
            let _ = commands.send(command);
        }
    }
}

pub async fn run(
    link: Link,
    settings: Settings,
    check: bool,
    mut carried: mpsc::UnboundedReceiver<Carried>,
    events: mpsc::UnboundedSender<(Link, LinkEvent)>,
) {
    loop {
        let at = match where_is(&link) {
            Ok(at) => at,
            Err(error) => {
                tracing::warn!(%link, %error, "the link cannot be spoken on yet");
                sleep(TRY_EVERY).await;
                continue;
            }
        };
        if let Err(error) = speak_on(&link, &at, settings, check, &mut carried, &events).await {
            tracing::warn!(%link, %error, "speaking on the link stopped; it is begun again");
        }
        sleep(TRY_EVERY).await;
    }
}

async fn speak_on(
    link: &Link,
    at: &Where,
    settings: Settings,
    check: bool,
    carried: &mut mpsc::UnboundedReceiver<Carried>,
    events: &mpsc::UnboundedSender<(Link, LinkEvent)>,
) -> io::Result<()> {
    let tell = |event: LinkEvent| {
        let _ = events.send((link.clone(), event));
    };
    let listener = TcpListener::bind(SocketAddrV6::new(at.own, BGP_PORT, 0, at.index)).await?;
    let advertiser = advertising(link, at.index)?;
    let mut switch = Netlink::open()
        .and_then(|mut netlink| netlink.routers_on(at.index))
        .ok()
        .and_then(|routers| switch_among(&routers, at.own));
    let (session_events, mut session_events_in) = mpsc::channel(EVENTS_WAITING);
    let mut running = Running {
        commands: BTreeMap::new(),
        tasks: JoinSet::new(),
        events: session_events,
        next: 0,
    };
    let mut connections = Connections::new(settings.router_id);
    let mut connecting: JoinSet<io::Result<tokio::net::TcpStream>> = JoinSet::new();
    let mut checking_now: Option<Checking> = None;
    let mut carrier = true;
    let mut advertise_at = Instant::now();
    let mut try_at = Instant::now();
    loop {
        if carrier
            && let Some(switch) = switch
            && !connections.opened(Opened::ByUs)
            && connecting.is_empty()
            && Instant::now() >= try_at
        {
            try_at = Instant::now() + TRY_EVERY;
            let name = link.clone();
            let to = SocketAddrV6::new(switch, BGP_PORT, 0, at.index);
            connecting.spawn(async move {
                let socket = TcpSocket::new_v6()?;
                socket.bind_device(Some(name.as_str().as_bytes()))?;
                let stream = timeout(CONNECT_PATIENCE, socket.connect(to.into()))
                    .await
                    .map_err(io::Error::other)??;
                stream.set_nodelay(true)?;
                Ok(stream)
            });
        }
        if check
            && checking_now.is_none()
            && let Some(switch) = switch
        {
            checking_now = checking(at, switch).await.ok();
        }
        let bfd_deadline = checking_now
            .as_ref()
            .and_then(|checking| checking.bfd.deadline());
        let bfd_send = checking_now
            .as_ref()
            .and_then(|checking| checking.next_send);
        let mut bfd_buffer = [0u8; 64];
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, from) = accepted?;
                let std::net::SocketAddr::V6(from) = from else { continue };
                if !from.ip().is_unicast_link_local() || !carrier {
                    continue;
                }
                switch.get_or_insert(*from.ip());
                let id = running.start(stream, settings);
                connections.add(id, Opened::ByThem);
            }
            Some(connected) = connecting.join_next(), if !connecting.is_empty() => {
                if let Ok(Ok(stream)) = connected {
                    let id = running.start(stream, settings);
                    connections.add(id, Opened::ByUs);
                }
            }
            Some((id, event)) = session_events_in.recv() => match event {
                Event::Agreed(agreed) => {
                    for loser in connections.agreed(id, agreed.peer_id) {
                        running.tell(loser, Command::Collision);
                    }
                }
                Event::Up(agreed) => {
                    for other in connections.up(id) {
                        running.tell(other, Command::Collision);
                    }
                    tell(LinkEvent::Up { agreed, own: at.own });
                }
                Event::Heard(heard) if connections.session() == Some(id) => tell(LinkEvent::Heard(heard)),
                Event::Refresh if connections.session() == Some(id) => tell(LinkEvent::Refresh),
                Event::TreatedAsWithdrawn(why) => {
                    tracing::warn!(%link, %why, "an update could not be read: the routes it names are taken as withdrawn");
                }
                Event::Heard(_) | Event::Refresh => {}
            },
            Some(finished) = running.tasks.join_next(), if !running.tasks.is_empty() => {
                if let Ok((id, ended)) = finished {
                    running.commands.remove(&id);
                    if connections.ended(id) {
                        tell(LinkEvent::Down(ended));
                    }
                }
            }
            command = carried.recv() => match command {
                Some(Carried::Send(messages)) => {
                    if let Some(session) = connections.session() {
                        running.tell(session, Command::Send(messages));
                    }
                }
                Some(Carried::Carrier(up)) => {
                    if up != carrier {
                        carrier = up;
                        tell(LinkEvent::Carrier(up));
                        if !up {
                            for id in running.commands.keys().copied().collect::<Vec<_>>() {
                                running.tell(id, Command::Close);
                            }
                            checking_now = None;
                        }
                    }
                }
                None => return Ok(()),
            },
            () = sleep_until(advertise_at) => {
                advertise_at = Instant::now() + ADVERTISE_EVERY;
                let all_nodes = SockAddr::from(SocketAddrV6::new(ALL_NODES, 0, 0, at.index));
                if let Err(error) = advertiser.get_ref().send_to(&advertisement(at.hardware), &all_nodes) {
                    tracing::debug!(%link, %error, "a router advertisement was not sent");
                }
            }
            heard = heard_advertisement(&advertiser, at.own) => {
                if let Some(found) = heard? {
                    switch = Some(found);
                }
            }
            () = sleep_until(try_at), if switch.is_some() && !connections.opened(Opened::ByUs) => {}
            () = sleep_until(bfd_deadline.unwrap_or_else(Instant::now)), if bfd_deadline.is_some() => {
                if let Some(checking) = checking_now.as_mut()
                    && let Some(change) = checking.bfd.expired(Instant::now())
                {
                    checked(change, &connections, &running, &tell);
                }
            }
            () = sleep_until(bfd_send.unwrap_or_else(Instant::now)), if bfd_send.is_some() => {
                if let Some(checking) = checking_now.as_mut() {
                    let packet = checking.bfd.packet();
                    let _ = checking.send.send_to(&packet.write(), checking.to).await;
                    checking.next_send = checking.bfd.interval().map(|interval| Instant::now() + jittered(interval));
                }
            }
            received = async {
                match checking_now.as_ref() {
                    Some(checking) => receive(&checking.receive, &mut bfd_buffer).await,
                    None => std::future::pending().await,
                }
            } => {
                let received = received?;
                if let (Some(checking), Some(from)) = (checking_now.as_mut(), received.from)
                    && received.came_over_this_link()
                    && *from.ip() == *checking.to.ip()
                    && let Some(packet) = bfd::Packet::read(&bfd_buffer[..received.length])
                {
                    let change = checking.bfd.received(&packet, Instant::now());
                    if checking.next_send.is_none() && checking.bfd.interval().is_some() {
                        checking.next_send = Some(Instant::now());
                    }
                    if checking.bfd.must_answer() {
                        let answer = checking.bfd.packet();
                        let _ = checking.send.send_to(&answer.write(), checking.to).await;
                    }
                    if let Some(change) = change {
                        checked(change, &connections, &running, &tell);
                    }
                }
            }
        }
    }
}

fn checked(
    change: bfd::Change,
    connections: &Connections,
    running: &Running,
    tell: &impl Fn(LinkEvent),
) {
    tell(LinkEvent::Checked(change));
    if let bfd::Change::Down(why) = change
        && why.is_path_failure()
        && let Some(session) = connections.session()
    {
        running.tell(session, Command::CheckFailed);
    }
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
