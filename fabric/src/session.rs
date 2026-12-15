use std::collections::{BTreeSet, VecDeque};
use std::io;
use std::net::Ipv4Addr;
use std::num::NonZeroU32;
use std::time::Duration;

use bytes::{Buf, BytesMut};
use ipnet::Ipv4Net;
use netgauze_bgp_pkt::BgpMessage;
use netgauze_bgp_pkt::capabilities::{
    BgpCapability, ExtendedNextHopEncoding, ExtendedNextHopEncodingCapability,
    FourOctetAsCapability, GracefulRestartAddressFamily, GracefulRestartCapability,
    MultiProtocolExtensionsCapability,
};
use netgauze_bgp_pkt::codec::{BgpCodec, BgpCodecDecoderError};
use netgauze_bgp_pkt::notification::{
    BgpNotificationMessage, CeaseError, FiniteStateMachineError, HoldTimerExpiredError,
    MessageHeaderError, OpenMessageError, UpdateMessageError,
};
use netgauze_bgp_pkt::open::{BgpOpenMessage, BgpOpenMessageParameter};
use netgauze_bgp_pkt::path_attribute::PathAttributeValue;
use netgauze_bgp_pkt::wire::deserializer::BgpMessageParsingError;
use netgauze_iana::address_family::{AddressFamily, AddressType};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_stream::StreamExt;
use tokio_util::codec::{Decoder, Encoder, FramedRead};

use crate::config::AsNumber;
use crate::salvage::as_withdrawn;
use crate::wire::{Change, EvpnKey, Family, Heard, codec, hear};

const AS_TRANS: u16 = 23456;
pub const RESTART_TIME: u16 = 120;
const HOLD_BEFORE_OPEN: Duration = Duration::from_secs(240);
const HEADER: usize = 19;
const LONGEST: usize = 4096;
const LAST_WORDS: Duration = Duration::from_secs(1);
const MOST_WAITING: usize = 8 << 20;
// RFC 5492 capability TLVs said back when missing: multiprotocol IPv4 unicast and
// L2VPN EVPN (1), extended next hop for IPv4 over IPv6 (5), four-octet AS (65).
const MULTIPROTOCOL_IPV4: [u8; 6] = [1, 4, 0, 1, 0, 1];
const MULTIPROTOCOL_EVPN: [u8; 6] = [1, 4, 0, 25, 0, 70];
const NEXT_HOP_IPV6: [u8; 8] = [5, 6, 0, 1, 0, 1, 0, 2];
const FOUR_OCTET: u8 = 65;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HoldTime(u16);

impl HoldTime {
    #[must_use]
    pub const fn new(seconds: u16) -> Option<Self> {
        match seconds {
            0..=2 => None,
            seconds => Some(Self(seconds)),
        }
    }

    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forwarding {
    Kept,
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    Fresh,
    Restarted(Forwarding),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub as_number: AsNumber,
    pub router_id: Ipv4Addr,
    pub hold: HoldTime,
    pub restart: Restart,
    pub most_routes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerRestart {
    pub restarted: bool,
    pub time: Duration,
    ipv4_kept: bool,
    evpn_kept: bool,
}

impl PeerRestart {
    fn from(capability: &GracefulRestartCapability) -> Self {
        let kept = |wanted: AddressType| {
            capability
                .address_families()
                .iter()
                .any(|family| family.address_type() == wanted && family.forwarding_state())
        };
        Self {
            restarted: capability.restart(),
            time: Duration::from_secs(u64::from(capability.time())),
            ipv4_kept: kept(AddressType::Ipv4Unicast),
            evpn_kept: kept(AddressType::L2VpnBgpEvpn),
        }
    }

    #[must_use]
    pub const fn kept_forwarding(&self, family: Family) -> bool {
        match family {
            Family::Ipv4 => self.ipv4_kept,
            Family::Evpn => self.evpn_kept,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agreed {
    pub peer_as: AsNumber,
    pub peer_id: Ipv4Addr,
    pub hold: Duration,
    pub peer_restart: Option<PeerRestart>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    WeNotified(BgpNotificationMessage),
    TheyNotified(BgpNotificationMessage),
    Closed,
    Unreadable(String),
    Asked,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Send(BgpMessage),
    Agreed(Agreed),
    Up(Agreed),
    Heard(Heard),
    TreatedAsWithdrawn(String),
    Refresh,
    End(Ended),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Counted {
    Endpoint(Ipv4Net),
    Evpn(EvpnKey),
}

#[derive(Debug)]
enum State {
    OpenSent,
    OpenConfirm(Agreed),
    Established {
        counted: BTreeSet<Counted>,
        peer: AsNumber,
    },
    Ended,
}

#[derive(Debug)]
pub struct Session {
    settings: Settings,
    state: State,
}

fn notify(notification: BgpNotificationMessage) -> Vec<Step> {
    vec![
        Step::Send(BgpMessage::Notification(notification.clone())),
        Step::End(Ended::WeNotified(notification)),
    ]
}

fn unexpected(state: &State) -> BgpNotificationMessage {
    let value = Box::default();
    BgpNotificationMessage::FiniteStateMachineError(match state {
        State::OpenSent => {
            FiniteStateMachineError::ReceiveUnexpectedMessageInOpenSentState { value }
        }
        State::OpenConfirm(_) => {
            FiniteStateMachineError::ReceiveUnexpectedMessageInOpenConfirmState { value }
        }
        State::Established { .. } | State::Ended => {
            FiniteStateMachineError::ReceiveUnexpectedMessageInEstablishedState { value }
        }
    })
}

impl Session {
    #[must_use]
    pub const fn new(settings: Settings) -> Self {
        Self {
            settings,
            state: State::OpenSent,
        }
    }

    #[must_use]
    pub fn open(&self) -> BgpMessage {
        let settings = &self.settings;
        let restarted = matches!(settings.restart, Restart::Restarted(_));
        let kept = settings.restart == Restart::Restarted(Forwarding::Kept);
        let capabilities = vec![
            BgpCapability::MultiProtocolExtensions(MultiProtocolExtensionsCapability::new(
                AddressType::Ipv4Unicast,
            )),
            BgpCapability::MultiProtocolExtensions(MultiProtocolExtensionsCapability::new(
                AddressType::L2VpnBgpEvpn,
            )),
            BgpCapability::FourOctetAs(FourOctetAsCapability::new(settings.as_number.get())),
            BgpCapability::ExtendedNextHopEncoding(ExtendedNextHopEncodingCapability::new(vec![
                ExtendedNextHopEncoding::new(AddressType::Ipv4Unicast, AddressFamily::IPv6),
            ])),
            BgpCapability::RouteRefresh,
            BgpCapability::GracefulRestartCapability(GracefulRestartCapability::new(
                restarted,
                false,
                RESTART_TIME,
                vec![
                    GracefulRestartAddressFamily::new(kept, AddressType::Ipv4Unicast),
                    GracefulRestartAddressFamily::new(kept, AddressType::L2VpnBgpEvpn),
                ],
            )),
        ];
        BgpMessage::Open(BgpOpenMessage::new(
            u16::try_from(settings.as_number.get()).unwrap_or(AS_TRANS),
            settings.hold.get(),
            settings.router_id,
            vec![BgpOpenMessageParameter::Capabilities(capabilities.into())],
        ))
    }

    fn agree(&self, theirs: &BgpOpenMessage) -> Result<Agreed, OpenMessageError> {
        let value = Box::default;
        let capabilities = theirs.capabilities();
        let offers = |wanted: AddressType| {
            capabilities.iter().any(|capability| {
                matches!(capability, BgpCapability::MultiProtocolExtensions(mp) if mp.address_type() == wanted)
            })
        };
        let next_hop = capabilities.iter().any(|capability| match capability {
            BgpCapability::ExtendedNextHopEncoding(encoding) => {
                encoding.encodings().iter().any(|one| {
                    one.address_type() == AddressType::Ipv4Unicast
                        && one.next_hop_afi() == AddressFamily::IPv6
                })
            }
            _ => false,
        });
        let four_octet = capabilities.iter().find_map(|capability| match capability {
            BgpCapability::FourOctetAs(four) => Some(four.asn4()),
            _ => None,
        });
        let mut missing = Vec::new();
        if !offers(AddressType::Ipv4Unicast) {
            missing.extend_from_slice(&MULTIPROTOCOL_IPV4);
        }
        if !offers(AddressType::L2VpnBgpEvpn) {
            missing.extend_from_slice(&MULTIPROTOCOL_EVPN);
        }
        if !next_hop {
            missing.extend_from_slice(&NEXT_HOP_IPV6);
        }
        if four_octet.is_none() {
            missing.extend_from_slice(&[FOUR_OCTET, 4]);
            missing.extend_from_slice(&self.settings.as_number.get().to_be_bytes());
        }
        let Some(number) = four_octet.filter(|_| missing.is_empty()) else {
            return Err(OpenMessageError::UnsupportedCapability {
                value: missing.into(),
            });
        };
        let two_octet = u16::try_from(number).unwrap_or(AS_TRANS);
        let peer_as = NonZeroU32::new(number)
            .filter(|_| theirs.my_as() == two_octet)
            .map(AsNumber::new)
            .ok_or(OpenMessageError::BadPeerAs { value: value() })?;
        if peer_as == self.settings.as_number {
            return Err(OpenMessageError::BadPeerAs { value: value() });
        }
        if theirs.bgp_id() == self.settings.router_id || theirs.bgp_id().is_unspecified() {
            return Err(OpenMessageError::BadBgpIdentifier { value: value() });
        }
        let hold = HoldTime::new(theirs.hold_time())
            .ok_or(OpenMessageError::UnacceptableHoldTime { value: value() })?;
        let peer_restart = capabilities.iter().find_map(|capability| match capability {
            BgpCapability::GracefulRestartCapability(restart) => Some(PeerRestart::from(restart)),
            _ => None,
        });
        Ok(Agreed {
            peer_as,
            peer_id: theirs.bgp_id(),
            hold: Duration::from_secs(u64::from(hold.min(self.settings.hold).get())),
            peer_restart,
        })
    }

    fn count(&mut self, heard: &Heard) -> Option<BgpNotificationMessage> {
        let State::Established { counted, .. } = &mut self.state else {
            return None;
        };
        let Heard::Changes(changes) = heard else {
            return None;
        };
        for change in changes {
            let (key, kept) = match change {
                Change::Endpoint { block, way } => (Counted::Endpoint(*block), way.is_some()),
                Change::Evpn { key, reach } => (Counted::Evpn(*key), reach.is_some()),
            };
            if kept {
                counted.insert(key);
            } else {
                counted.remove(&key);
            }
        }
        (counted.len() > self.settings.most_routes).then(|| {
            BgpNotificationMessage::CeaseError(CeaseError::MaximumNumberOfPrefixesReached {
                value: Box::default(),
            })
        })
    }

    fn heard(&mut self, heard: Heard) -> Vec<Step> {
        match self.count(&heard) {
            Some(notification) => notify(notification),
            None => vec![Step::Heard(heard)],
        }
    }

    fn ended(&mut self, steps: Vec<Step>) -> Vec<Step> {
        if steps.iter().any(|step| matches!(step, Step::End(_))) {
            self.state = State::Ended;
        }
        steps
    }

    pub fn received(&mut self, message: BgpMessage) -> Vec<Step> {
        let steps = match (&self.state, message) {
            (State::Ended, _) => vec![],
            (_, BgpMessage::Notification(notification)) => {
                vec![Step::End(Ended::TheyNotified(notification))]
            }
            (State::OpenSent, BgpMessage::Open(theirs)) => match self.agree(&theirs) {
                Ok(agreed) => {
                    self.state = State::OpenConfirm(agreed);
                    vec![Step::Agreed(agreed), Step::Send(BgpMessage::KeepAlive)]
                }
                Err(error) => notify(BgpNotificationMessage::OpenMessageError(error)),
            },
            (State::OpenConfirm(agreed), BgpMessage::KeepAlive) => {
                let agreed = *agreed;
                self.state = State::Established {
                    counted: BTreeSet::new(),
                    peer: agreed.peer_as,
                };
                vec![Step::Up(agreed)]
            }
            (State::Established { .. }, BgpMessage::KeepAlive) => vec![],
            (State::Established { .. }, BgpMessage::RouteRefresh(_)) => vec![Step::Refresh],
            (State::Established { peer, .. }, BgpMessage::Update(update)) => {
                let count = |reach: bool| {
                    update
                        .path_attributes()
                        .iter()
                        .filter(|attribute| match attribute.value() {
                            PathAttributeValue::MpReach(_) => reach,
                            PathAttributeValue::MpUnreach(_) => !reach,
                            _ => false,
                        })
                        .count()
                };
                if count(true) > 1 || count(false) > 1 {
                    notify(BgpNotificationMessage::UpdateMessageError(
                        UpdateMessageError::MalformedAttributeList {
                            value: Box::default(),
                        },
                    ))
                } else {
                    let heard = hear(&update, self.settings.as_number, *peer);
                    self.heard(heard)
                }
            }
            (state, _) => notify(unexpected(state)),
        };
        self.ended(steps)
    }

    pub fn unreadable(&mut self, frame: &[u8], error: BgpMessageParsingError) -> Vec<Step> {
        let steps = match &self.state {
            State::Ended => vec![],
            State::Established { peer, .. }
                if matches!(
                    error,
                    BgpMessageParsingError::BgpUpdateMessageParsingError(_)
                ) =>
            {
                match self.withdrawing(frame, *peer) {
                    Some(changes) => {
                        let mut steps = self.heard(Heard::Changes(changes));
                        steps.push(Step::TreatedAsWithdrawn(error.to_string()));
                        steps
                    }
                    None => notify(BgpNotificationMessage::from(error)),
                }
            }
            _ => notify(BgpNotificationMessage::from(error)),
        };
        self.ended(steps)
    }

    fn withdrawing(&self, frame: &[u8], peer: AsNumber) -> Option<Vec<Change>> {
        let mut changes = Vec::new();
        for update in as_withdrawn(frame)? {
            let Ok(Some((BgpMessage::Update(update), _))) =
                codec().decode(&mut BytesMut::from(&update[..]))
            else {
                return None;
            };
            if let Heard::Changes(withdrawn) = hear(&update, self.settings.as_number, peer) {
                changes.extend(withdrawn);
            }
        }
        Some(changes)
    }

    pub fn hold_expired(&mut self) -> Vec<Step> {
        self.state = State::Ended;
        notify(BgpNotificationMessage::HoldTimerExpiredError(
            HoldTimerExpiredError::Unspecific {
                sub_code: 0,
                value: Box::default(),
            },
        ))
    }
}

#[must_use]
pub fn keeps_the_one_it_opened(own_id: Ipv4Addr, their_id: Ipv4Addr) -> bool {
    u32::from(own_id) > u32::from(their_id)
}

#[derive(Debug)]
pub enum Command {
    Send(Vec<BgpMessage>),
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Up(Agreed),
    Heard(Heard),
    TreatedAsWithdrawn(String),
    Refresh,
}

enum Frame {
    Message(BgpMessage),
    Unreadable {
        bytes: BytesMut,
        error: BgpMessageParsingError,
    },
}

#[derive(Debug, thiserror::Error)]
enum Framing {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("a message of {0} bytes")]
    Length(u16),
    #[error("{0}")]
    Codec(String),
}

struct Frames;

impl Decoder for Frames {
    type Item = Frame;
    type Error = Framing;

    fn decode(&mut self, buffer: &mut BytesMut) -> Result<Option<Frame>, Framing> {
        let Some(&[high, low]) = buffer.get(HEADER - 3..HEADER - 1) else {
            return Ok(None);
        };
        let length = u16::from_be_bytes([high, low]);
        if !(HEADER..=LONGEST).contains(&usize::from(length)) {
            return Err(Framing::Length(length));
        }
        if buffer.len() < usize::from(length) {
            buffer.reserve(usize::from(length) - buffer.len());
            return Ok(None);
        }
        let bytes = buffer.split_to(usize::from(length));
        match codec().decode(&mut bytes.clone()) {
            Ok(Some((message, _))) => Ok(Some(Frame::Message(message))),
            Err(BgpCodecDecoderError::BgpMessageParsingError(error)) => {
                Ok(Some(Frame::Unreadable { bytes, error }))
            }
            Ok(None) => Err(Framing::Codec("a whole message read as incomplete".into())),
            Err(error) => Err(Framing::Codec(error.to_string())),
        }
    }
}

#[derive(Default)]
struct Outgoing {
    bytes: BytesMut,
    stalled_since: Option<Instant>,
    progress: usize,
}

impl Outgoing {
    fn push(&mut self, message: BgpMessage) -> Result<(), Ended> {
        BgpCodec::new(true)
            .encode(message, &mut self.bytes)
            .map_err(|error| Ended::Unreadable(format!("{error:?}")))?;
        self.stalled_since.get_or_insert_with(Instant::now);
        Ok(())
    }

    fn wrote(&mut self, count: usize) {
        self.bytes.advance(count);
        self.progress += count;
        if self.bytes.is_empty() {
            self.stalled_since = None;
            self.progress = 0;
        } else if self.progress >= LONGEST {
            self.stalled_since = Some(Instant::now());
            self.progress = 0;
        }
    }

    async fn finish<W: AsyncWrite + Unpin>(mut self, writer: &mut W) {
        let _ = timeout(LAST_WORDS, async {
            while !self.bytes.is_empty() {
                match writer.write(&self.bytes).await {
                    Ok(0) | Err(_) => return,
                    Ok(count) => self.bytes.advance(count),
                }
            }
            let _ = writer.flush().await;
        })
        .await;
    }
}

fn out_of_resources() -> BgpNotificationMessage {
    BgpNotificationMessage::CeaseError(CeaseError::OutOfResources {
        value: Box::default(),
    })
}

async fn give_up<W: AsyncWrite + Unpin>(mut out: Outgoing, writer: &mut W) -> Ended {
    let notification = out_of_resources();
    out.bytes.clear();
    let _ = out.push(BgpMessage::Notification(notification.clone()));
    out.finish(writer).await;
    Ended::WeNotified(notification)
}

fn read(session: &mut Session, read: Option<Result<Frame, Framing>>) -> Vec<Step> {
    match read {
        Some(Ok(Frame::Message(message))) => session.received(message),
        Some(Ok(Frame::Unreadable { bytes, error })) => session.unreadable(&bytes, error),
        Some(Err(Framing::Length(length))) => {
            session.state = State::Ended;
            notify(BgpNotificationMessage::MessageHeaderError(
                MessageHeaderError::BadMessageLength {
                    value: length.to_be_bytes().into(),
                },
            ))
        }
        Some(Err(Framing::Io(_))) | None => vec![Step::End(Ended::Closed)],
        Some(Err(error @ Framing::Codec(_))) => {
            vec![Step::End(Ended::Unreadable(error.to_string()))]
        }
    }
}

pub async fn drive<S>(
    io: S,
    mut session: Session,
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::Sender<Event>,
) -> Ended
where
    S: AsyncRead + AsyncWrite,
{
    let (reader, mut writer) = tokio::io::split(io);
    let mut reader = FramedRead::new(reader, Frames);
    let mut out = Outgoing::default();
    if let Err(ended) = out.push(session.open()) {
        return ended;
    }
    let mut hold = HOLD_BEFORE_OPEN;
    let mut deadline = Instant::now() + hold;
    let mut keepalive_at: Option<Instant> = None;
    let mut waiting: VecDeque<Event> = VecDeque::new();
    let mut waiting_since: Option<Instant> = None;
    loop {
        let reading = waiting.is_empty();
        let taken_by = waiting_since.map(|since| since + hold);
        let write_deadline = out.stalled_since.map(|since| since + hold);
        let steps = tokio::select! {
            biased;
            () = sleep_until(keepalive_at.unwrap_or(deadline)), if keepalive_at.is_some() => {
                keepalive_at = Some(Instant::now() + hold / 3);
                vec![Step::Send(BgpMessage::KeepAlive)]
            }
            written = writer.write(&out.bytes), if !out.bytes.is_empty() => match written {
                Ok(0) | Err(_) => return Ended::Closed,
                Ok(count) => {
                    out.wrote(count);
                    vec![]
                }
            },
            frame = reader.next(), if reading => {
                deadline = Instant::now() + hold;
                read(&mut session, frame)
            }
            command = commands.recv() => match command {
                Some(Command::Send(messages)) => messages.into_iter().map(Step::Send).collect(),
                Some(Command::Close) | None => {
                    let notification = BgpNotificationMessage::CeaseError(CeaseError::AdministrativeShutdown { value: Box::default() });
                    let _ = out.push(BgpMessage::Notification(notification));
                    out.finish(&mut writer).await;
                    return Ended::Asked;
                }
            },
            permit = events.reserve(), if !reading => {
                let Ok(permit) = permit else {
                    out.finish(&mut writer).await;
                    return Ended::Asked;
                };
                if let Some(event) = waiting.pop_front() {
                    permit.send(event);
                }
                waiting_since = (!waiting.is_empty()).then(Instant::now);
                if waiting.is_empty() {
                    deadline = Instant::now() + hold;
                }
                vec![]
            }
            () = sleep_until(taken_by.unwrap_or(deadline)), if taken_by.is_some() => {
                return give_up(out, &mut writer).await;
            }
            () = sleep_until(deadline), if reading => session.hold_expired(),
            () = sleep_until(write_deadline.unwrap_or(deadline)), if write_deadline.is_some() => session.hold_expired(),
        };
        for step in steps {
            match step {
                Step::Send(message) => {
                    if let Err(ended) = out.push(message) {
                        return ended;
                    }
                }
                Step::Agreed(agreed) => {
                    hold = agreed.hold;
                    deadline = Instant::now() + hold;
                    keepalive_at = Some(Instant::now() + hold / 3);
                }
                Step::Up(agreed) => waiting.push_back(Event::Up(agreed)),
                Step::Heard(heard) => waiting.push_back(Event::Heard(heard)),
                Step::TreatedAsWithdrawn(why) => waiting.push_back(Event::TreatedAsWithdrawn(why)),
                Step::Refresh => waiting.push_back(Event::Refresh),
                Step::End(ended) => {
                    out.finish(&mut writer).await;
                    return ended;
                }
            }
        }
        if !waiting.is_empty() && waiting_since.is_none() {
            waiting_since = Some(Instant::now());
        }
        if out.bytes.len() > MOST_WAITING {
            return give_up(out, &mut writer).await;
        }
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
