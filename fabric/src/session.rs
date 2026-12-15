use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::num::NonZeroU32;
use std::time::Duration;

use bytes::BytesMut;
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
    OpenMessageError,
};
use netgauze_bgp_pkt::open::{BgpOpenMessage, BgpOpenMessageParameter};
use netgauze_iana::address_family::{AddressFamily, AddressType};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};
use tokio_stream::StreamExt;
use tokio_util::codec::{Encoder, FramedRead};

use crate::config::AsNumber;
use crate::wire::{Change, EvpnKey, Heard, hear};

const AS_TRANS: u16 = 23456;
pub const RESTART_TIME: u16 = 120;
const HOLD_BEFORE_OPEN: Duration = Duration::from_secs(240);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    Fresh,
    KeptForwarding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub as_number: AsNumber,
    pub router_id: Ipv4Addr,
    pub hold: u16,
    pub restart: Restart,
    pub most_routes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agreed {
    pub peer_as: AsNumber,
    pub peer_id: Ipv4Addr,
    pub hold: Option<Duration>,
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
    Up(Agreed),
    Heard(Heard),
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
                settings.restart == Restart::KeptForwarding,
                false,
                RESTART_TIME,
                vec![
                    GracefulRestartAddressFamily::new(true, AddressType::Ipv4Unicast),
                    GracefulRestartAddressFamily::new(true, AddressType::L2VpnBgpEvpn),
                ],
            )),
        ];
        BgpMessage::Open(BgpOpenMessage::new(
            u16::try_from(settings.as_number.get()).unwrap_or(AS_TRANS),
            settings.hold,
            settings.router_id,
            vec![BgpOpenMessageParameter::Capabilities(capabilities.into())],
        ))
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(
            self.state,
            State::OpenConfirm(_) | State::Established { .. }
        )
    }

    fn agree(&self, theirs: &BgpOpenMessage) -> Result<Agreed, OpenMessageError> {
        let value = Box::default;
        let capabilities = theirs.capabilities();
        let four_octet = capabilities.iter().find_map(|capability| match capability {
            BgpCapability::FourOctetAs(four) => Some(four.asn4()),
            _ => None,
        });
        let number = four_octet.unwrap_or_else(|| u32::from(theirs.my_as()));
        let peer_as = NonZeroU32::new(number)
            .map(AsNumber::new)
            .ok_or(OpenMessageError::BadPeerAs { value: value() })?;
        if peer_as == self.settings.as_number {
            return Err(OpenMessageError::BadPeerAs { value: value() });
        }
        if theirs.bgp_id() == self.settings.router_id || theirs.bgp_id().is_unspecified() {
            return Err(OpenMessageError::BadBgpIdentifier { value: value() });
        }
        let hold = match theirs.hold_time() {
            0 => None,
            1 | 2 => return Err(OpenMessageError::UnacceptableHoldTime { value: value() }),
            theirs => Some(Duration::from_secs(u64::from(
                theirs.min(self.settings.hold),
            ))),
        };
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
        if !(offers(AddressType::Ipv4Unicast) && offers(AddressType::L2VpnBgpEvpn) && next_hop) {
            return Err(OpenMessageError::UnsupportedCapability { value: value() });
        }
        Ok(Agreed {
            peer_as,
            peer_id: theirs.bgp_id(),
            hold,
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

    pub fn received(&mut self, message: BgpMessage) -> Vec<Step> {
        let steps = match (&self.state, message) {
            (State::Ended, _) => vec![],
            (_, BgpMessage::Notification(notification)) => {
                vec![Step::End(Ended::TheyNotified(notification))]
            }
            (State::OpenSent, BgpMessage::Open(theirs)) => match self.agree(&theirs) {
                Ok(agreed) => {
                    self.state = State::OpenConfirm(agreed);
                    vec![Step::Send(BgpMessage::KeepAlive)]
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
                let heard = hear(&update, self.settings.as_number, *peer);
                match self.count(&heard) {
                    Some(notification) => notify(notification),
                    None => vec![Step::Heard(heard)],
                }
            }
            (state, _) => notify(unexpected(state)),
        };
        if steps.iter().any(|step| matches!(step, Step::End(_))) {
            self.state = State::Ended;
        }
        steps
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
    Refresh,
}

async fn write<W: AsyncWrite + Unpin>(
    writer: &mut W,
    messages: Vec<BgpMessage>,
) -> Result<(), Ended> {
    let mut buffer = BytesMut::new();
    let mut codec = BgpCodec::new(true);
    for message in messages {
        codec
            .encode(message, &mut buffer)
            .map_err(|error| Ended::Unreadable(format!("{error:?}")))?;
    }
    writer.write_all(&buffer).await.map_err(|_| Ended::Closed)?;
    writer.flush().await.map_err(|_| Ended::Closed)
}

pub async fn drive<S>(
    io: S,
    mut session: Session,
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<Event>,
) -> Ended
where
    S: AsyncRead + AsyncWrite,
{
    let (reader, mut writer) = tokio::io::split(io);
    let mut reader = FramedRead::new(reader, BgpCodec::new(true));
    if let Err(ended) = write(&mut writer, vec![session.open()]).await {
        return ended;
    }
    let mut hold = Some(HOLD_BEFORE_OPEN);
    let mut deadline = Instant::now() + HOLD_BEFORE_OPEN;
    let mut keepalive_at: Option<Instant> = None;
    loop {
        let steps = tokio::select! {
            read = reader.next() => {
                if let Some(hold) = hold { deadline = Instant::now() + hold; }
                match read {
                    Some(Ok((message, _passed_over))) => session.received(message),
                    Some(Err(BgpCodecDecoderError::BgpMessageParsingError(error))) => {
                        notify(BgpNotificationMessage::from(error))
                    }
                    Some(Err(error)) => vec![Step::End(Ended::Unreadable(error.to_string()))],
                    None => vec![Step::End(Ended::Closed)],
                }
            }
            () = sleep_until(deadline), if hold.is_some() => session.hold_expired(),
            () = sleep_until(keepalive_at.unwrap_or(deadline)), if keepalive_at.is_some() => {
                keepalive_at = hold.map(|hold| Instant::now() + hold / 3);
                vec![Step::Send(BgpMessage::KeepAlive)]
            }
            command = commands.recv() => match command {
                Some(Command::Send(messages)) => messages.into_iter().map(Step::Send).collect(),
                Some(Command::Close) | None => {
                    let notification = BgpNotificationMessage::CeaseError(CeaseError::AdministrativeShutdown { value: Box::default() });
                    let _ = write(&mut writer, vec![BgpMessage::Notification(notification)]).await;
                    return Ended::Asked;
                }
            },
        };
        let mut sending = Vec::new();
        for step in steps {
            match step {
                Step::Send(message) => sending.push(message),
                Step::Up(agreed) => {
                    hold = agreed.hold;
                    if let Some(hold) = hold {
                        deadline = Instant::now() + hold;
                    }
                    keepalive_at = hold.map(|hold| Instant::now() + hold / 3);
                    let _ = events.send(Event::Up(agreed));
                }
                Step::Heard(heard) => {
                    let _ = events.send(Event::Heard(heard));
                }
                Step::Refresh => {
                    let _ = events.send(Event::Refresh);
                }
                Step::End(ended) => {
                    let _ = write(&mut writer, sending).await;
                    return ended;
                }
            }
        }
        if !session.is_open() && keepalive_at.is_some() {
            keepalive_at = None;
        }
        if let Err(ended) = write(&mut writer, sending).await {
            return ended;
        }
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
