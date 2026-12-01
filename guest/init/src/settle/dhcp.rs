use std::net::Ipv4Addr;
use std::time::Duration;

const COOKIE: [u8; 4] = [99, 130, 83, 99];
const FIXED: usize = 236;
const BROADCAST: u16 = 0x8000;
const ETHERNET: u8 = 1;
const ASKING: u8 = 1;
const ANSWERING: u8 = 2;

const PAD: u8 = 0;
const MASK: u8 = 1;
const ROUTER: u8 = 3;
const SERVERS: u8 = 6;
const MTU: u8 = 26;
const WANTED: u8 = 50;
const LEASE: u8 = 51;
const KIND: u8 = 53;
const SERVER: u8 = 54;
const ASKED: u8 = 55;
const END: u8 = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hardware(pub [u8; 6]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Xid(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Offer,
    Ack,
    Nak,
    Other(u8),
}

impl Kind {
    fn of(code: u8) -> Self {
        match code {
            2 => Self::Offer,
            5 => Self::Ack,
            6 => Self::Nak,
            other => Self::Other(other),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub xid: Xid,
    pub hardware: Hardware,
    pub kind: Kind,
    pub yours: Ipv4Addr,
    pub mask: Option<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
    pub servers: Vec<Ipv4Addr>,
    pub mtu: Option<u16>,
    pub lease: Option<Lease>,
    pub server: Option<Ipv4Addr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lease {
    For(Duration),
    Forever,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Unreadable {
    Short,
    NotAnAnswer,
    NoCookie,
    NoKind,
}

pub fn discover(xid: Xid, hardware: Hardware) -> Vec<u8> {
    let mut message = fixed(xid, hardware);
    option(&mut message, KIND, &[1]);
    option(&mut message, ASKED, &[MASK, ROUTER, SERVERS, MTU, LEASE]);
    message.push(END);
    message
}

pub fn request(xid: Xid, hardware: Hardware, wanted: Ipv4Addr, server: Ipv4Addr) -> Vec<u8> {
    let mut message = fixed(xid, hardware);
    option(&mut message, KIND, &[3]);
    option(&mut message, WANTED, &wanted.octets());
    option(&mut message, SERVER, &server.octets());
    option(&mut message, ASKED, &[MASK, ROUTER, SERVERS, MTU, LEASE]);
    message.push(END);
    message
}

fn fixed(Xid(xid): Xid, Hardware(hardware): Hardware) -> Vec<u8> {
    let mut message = vec![0; FIXED];
    message[0] = ASKING;
    message[1] = ETHERNET;
    message[2] = 6;
    message[4..8].copy_from_slice(&xid.to_be_bytes());
    message[10..12].copy_from_slice(&BROADCAST.to_be_bytes());
    message[28..34].copy_from_slice(&hardware);
    message.extend_from_slice(&COOKIE);
    message
}

fn option(message: &mut Vec<u8>, code: u8, value: &[u8]) {
    message.push(code);
    message.push(u8::try_from(value.len()).unwrap_or(u8::MAX));
    message.extend_from_slice(value);
}

fn address(bytes: &[u8]) -> Option<Ipv4Addr> {
    <[u8; 4]>::try_from(bytes).ok().map(Ipv4Addr::from)
}

pub fn parse(bytes: &[u8]) -> Result<Reply, Unreadable> {
    let (fixed, rest) = bytes.split_at_checked(FIXED).ok_or(Unreadable::Short)?;
    if fixed[0] != ANSWERING {
        return Err(Unreadable::NotAnAnswer);
    }
    let options = rest.strip_prefix(&COOKIE).ok_or(Unreadable::NoCookie)?;
    let mut hardware = [0; 6];
    hardware.copy_from_slice(&fixed[28..34]);
    let mut reply = Reply {
        xid: Xid(u32::from_be_bytes([fixed[4], fixed[5], fixed[6], fixed[7]])),
        hardware: Hardware(hardware),
        kind: Kind::Other(0),
        yours: Ipv4Addr::new(fixed[16], fixed[17], fixed[18], fixed[19]),
        mask: None,
        router: None,
        servers: Vec::new(),
        mtu: None,
        lease: None,
        server: None,
    };
    let mut kind = None;
    let mut at = options;
    while let [code, rest @ ..] = at {
        match *code {
            PAD => {
                at = rest;
                continue;
            }
            END => break,
            _ => {}
        }
        let Some((&length, rest)) = rest.split_first() else {
            break;
        };
        let Some((value, rest)) = rest.split_at_checked(usize::from(length)) else {
            break;
        };
        at = rest;
        match *code {
            KIND => kind = value.first().copied().map(Kind::of),
            MASK => reply.mask = address(value),
            ROUTER => reply.router = value.get(..4).and_then(address),
            SERVERS => {
                reply.servers = value
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(Ipv4Addr::from)
                    .collect();
            }
            MTU => {
                reply.mtu = <[u8; 2]>::try_from(value).ok().map(u16::from_be_bytes);
            }
            LEASE => {
                reply.lease =
                    <[u8; 4]>::try_from(value)
                        .ok()
                        .map(u32::from_be_bytes)
                        .map(|seconds| match seconds {
                            u32::MAX => Lease::Forever,
                            seconds => Lease::For(Duration::from_secs(u64::from(seconds))),
                        });
            }
            SERVER => reply.server = address(value),
            _ => {}
        }
    }
    reply.kind = kind.ok_or(Unreadable::NoKind)?;
    Ok(reply)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub address: Ipv4Addr,
    pub prefix: u8,
    pub gateway: Option<Ipv4Addr>,
    pub mtu: Option<u16>,
    pub servers: Vec<Ipv4Addr>,
    pub lease: Lease,
}

impl Settings {
    pub fn from_ack(reply: &Reply) -> Self {
        let mask = reply.mask.unwrap_or_else(|| natural(reply.yours));
        let prefix = u8::try_from(u32::from(mask).leading_ones()).unwrap_or(32);
        Self {
            address: reply.yours,
            prefix,
            gateway: reply.router,
            mtu: reply.mtu,
            servers: reply.servers.clone(),
            lease: reply.lease.unwrap_or(Lease::Forever),
        }
    }

    pub fn mask(&self) -> Ipv4Addr {
        Ipv4Addr::from(
            u32::MAX
                .checked_shl(32 - u32::from(self.prefix))
                .unwrap_or(0),
        )
    }

    pub fn renew(&self) -> Option<Duration> {
        match self.lease {
            Lease::For(lease) => Some(lease / 2),
            Lease::Forever => None,
        }
    }
}

fn natural(address: Ipv4Addr) -> Ipv4Addr {
    match address.octets()[0] {
        0..=127 => Ipv4Addr::new(255, 0, 0, 0),
        128..=191 => Ipv4Addr::new(255, 255, 0, 0),
        _ => Ipv4Addr::new(255, 255, 255, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HARDWARE: Hardware = Hardware([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);

    fn answer(kind: u8, options: &[(u8, &[u8])]) -> Vec<u8> {
        let mut message = vec![0; FIXED];
        message[0] = ANSWERING;
        message[1] = ETHERNET;
        message[2] = 6;
        message[4..8].copy_from_slice(&0xdead_beef_u32.to_be_bytes());
        message[16..20].copy_from_slice(&[10, 0, 3, 7]);
        message[28..34].copy_from_slice(&HARDWARE.0);
        message.extend_from_slice(&COOKIE);
        option(&mut message, KIND, &[kind]);
        message.push(PAD);
        for (code, value) in options {
            option(&mut message, *code, value);
        }
        message.push(END);
        message
    }

    fn full(kind: u8) -> Vec<u8> {
        answer(
            kind,
            &[
                (MASK, &[255, 255, 255, 0]),
                (ROUTER, &[10, 0, 3, 1]),
                (SERVERS, &[1, 1, 1, 1, 8, 8, 4, 4]),
                (MTU, &1400_u16.to_be_bytes()),
                (LEASE, &3600_u32.to_be_bytes()),
                (SERVER, &[10, 0, 3, 1]),
            ],
        )
    }

    #[test]
    fn a_discover_asks_for_an_answer_by_broadcast() {
        let message = discover(Xid(0x0102_0304), HARDWARE);
        assert_eq!(message[0], ASKING);
        assert_eq!(&message[1..3], &[ETHERNET, 6]);
        assert_eq!(&message[4..8], &[1, 2, 3, 4]);
        assert_eq!(&message[10..12], &[0x80, 0]);
        assert_eq!(&message[28..34], &HARDWARE.0);
        assert_eq!(&message[FIXED..FIXED + 4], &COOKIE);
        assert_eq!(&message[FIXED + 4..FIXED + 7], &[KIND, 1, 1]);
        assert_eq!(
            &message[FIXED + 7..FIXED + 14],
            &[ASKED, 5, MASK, ROUTER, SERVERS, MTU, LEASE]
        );
        assert_eq!(message.last(), Some(&END));
    }

    #[test]
    fn a_request_names_the_address_and_the_server() {
        let message = request(
            Xid(7),
            HARDWARE,
            Ipv4Addr::new(10, 0, 3, 7),
            Ipv4Addr::new(10, 0, 3, 1),
        );
        let options = &message[FIXED + 4..];
        assert_eq!(&options[..3], &[KIND, 1, 3]);
        assert_eq!(&options[3..9], &[WANTED, 4, 10, 0, 3, 7]);
        assert_eq!(&options[9..15], &[SERVER, 4, 10, 0, 3, 1]);
    }

    #[test]
    fn an_offer_is_read_with_every_option() {
        let reply = parse(&full(2)).expect("readable");
        assert_eq!(
            reply,
            Reply {
                xid: Xid(0xdead_beef),
                hardware: HARDWARE,
                kind: Kind::Offer,
                yours: Ipv4Addr::new(10, 0, 3, 7),
                mask: Some(Ipv4Addr::new(255, 255, 255, 0)),
                router: Some(Ipv4Addr::new(10, 0, 3, 1)),
                servers: vec![Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 4, 4)],
                mtu: Some(1400),
                lease: Some(Lease::For(Duration::from_secs(3600))),
                server: Some(Ipv4Addr::new(10, 0, 3, 1)),
            }
        );
    }

    #[test]
    fn an_ack_gives_the_nets_settings() {
        let reply = parse(&full(5)).expect("readable");
        assert_eq!(reply.kind, Kind::Ack);
        let settings = Settings::from_ack(&reply);
        assert_eq!(
            settings,
            Settings {
                address: Ipv4Addr::new(10, 0, 3, 7),
                prefix: 24,
                gateway: Some(Ipv4Addr::new(10, 0, 3, 1)),
                mtu: Some(1400),
                servers: vec![Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 4, 4)],
                lease: Lease::For(Duration::from_secs(3600)),
            }
        );
        assert_eq!(settings.mask(), Ipv4Addr::new(255, 255, 255, 0));
        assert_eq!(settings.renew(), Some(Duration::from_secs(1800)));
    }

    #[test]
    fn an_ack_without_options_keeps_the_device_as_it_is() {
        let settings = Settings::from_ack(&parse(&answer(5, &[])).expect("readable"));
        assert_eq!(settings.prefix, 8);
        assert_eq!(settings.gateway, None);
        assert_eq!(settings.mtu, None);
        assert_eq!(settings.lease, Lease::Forever);
        assert_eq!(settings.renew(), None);
    }

    #[test]
    fn a_lease_of_all_ones_is_forever() {
        let reply = parse(&answer(5, &[(LEASE, &u32::MAX.to_be_bytes())])).expect("readable");
        assert_eq!(reply.lease, Some(Lease::Forever));
    }

    #[test]
    fn what_is_not_an_answer_is_unreadable() {
        assert_eq!(parse(&[2; 10]), Err(Unreadable::Short));
        assert_eq!(
            parse(&discover(Xid(1), HARDWARE)),
            Err(Unreadable::NotAnAnswer)
        );
        let mut nocookie = full(5);
        nocookie[FIXED] = 0;
        assert_eq!(parse(&nocookie), Err(Unreadable::NoCookie));
        let mut nokind = full(5);
        nokind.truncate(FIXED + 4);
        nokind.push(END);
        assert_eq!(parse(&nokind), Err(Unreadable::NoKind));
    }

    #[test]
    fn a_cut_option_ends_the_reading() {
        let mut cut = answer(6, &[]);
        cut.pop();
        cut.extend_from_slice(&[SERVERS, 8, 1, 1]);
        let reply = parse(&cut).expect("readable");
        assert_eq!(reply.kind, Kind::Nak);
        assert!(reply.servers.is_empty());
    }
}
