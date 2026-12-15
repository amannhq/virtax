use std::net::Ipv6Addr;

use bytes::BytesMut;
use netgauze_bgp_pkt::iana::RouteRefreshSubcode;
use netgauze_bgp_pkt::route_refresh::BgpRouteRefreshMessage;
use netgauze_iana::address_family::AddressType;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio_util::codec::Decoder;

use super::*;
use crate::config::EndpointAddress;
use crate::wire::{Family, Own, RouterAddress, Way, announce_endpoint, end_of_rib};

fn number(n: u32) -> AsNumber {
    AsNumber::new(NonZeroU32::new(n).expect("not zero"))
}

fn settings() -> Settings {
    Settings {
        as_number: number(65012),
        router_id: Ipv4Addr::new(10, 255, 0, 12),
        hold: 9,
        restart: Restart::Fresh,
        most_routes: 3,
    }
}

fn leaf_open(asn: u32, id: Ipv4Addr, hold: u16) -> BgpMessage {
    let mut leaf = Session::new(Settings {
        as_number: number(asn),
        router_id: id,
        hold,
        ..settings()
    });
    leaf.state = State::OpenSent;
    leaf.open()
}

struct Leaf {
    io: DuplexStream,
    buffer: BytesMut,
}

impl Leaf {
    async fn send(&mut self, message: BgpMessage) {
        let mut out = BytesMut::new();
        BgpCodec::new(true)
            .encode(message, &mut out)
            .expect("written");
        self.io.write_all(&out).await.expect("sent");
    }

    async fn next(&mut self) -> Option<BgpMessage> {
        loop {
            if let Some((message, _)) = BgpCodec::new(true)
                .decode(&mut self.buffer)
                .expect("readable")
            {
                return Some(message);
            }
            let mut chunk = [0u8; 4096];
            let read = self.io.read(&mut chunk).await.expect("read");
            if read == 0 {
                return None;
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }
}

struct Speaker {
    commands: mpsc::UnboundedSender<Command>,
    events: mpsc::UnboundedReceiver<Event>,
    ended: tokio::task::JoinHandle<Ended>,
}

fn start(settings: Settings) -> (Speaker, Leaf) {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (commands, commands_in) = mpsc::unbounded_channel();
    let (events_out, events) = mpsc::unbounded_channel();
    let ended = tokio::spawn(drive(ours, Session::new(settings), commands_in, events_out));
    (
        Speaker {
            commands,
            events,
            ended,
        },
        Leaf {
            io: theirs,
            buffer: BytesMut::new(),
        },
    )
}

async fn establish(settings: Settings) -> (Speaker, Leaf, Agreed) {
    let (mut speaker, mut leaf) = start(settings);
    let Some(BgpMessage::Open(_)) = leaf.next().await else {
        panic!("an OPEN first")
    };
    leaf.send(leaf_open(65201, Ipv4Addr::new(10, 255, 1, 1), 3))
        .await;
    assert_eq!(leaf.next().await, Some(BgpMessage::KeepAlive));
    leaf.send(BgpMessage::KeepAlive).await;
    let Some(Event::Up(agreed)) = speaker.events.recv().await else {
        panic!("up")
    };
    (speaker, leaf, agreed)
}

#[test]
fn the_open_says_both_families_the_next_hop_four_octets_and_a_restart_of_two_minutes() {
    let open = Session::new(Settings {
        restart: Restart::KeptForwarding,
        ..settings()
    })
    .open();
    let BgpMessage::Open(open) = open else {
        panic!("an OPEN")
    };
    assert_eq!(open.hold_time(), 9);
    let capabilities = open.capabilities();
    let restart = capabilities
        .iter()
        .find_map(|capability| match capability {
            BgpCapability::GracefulRestartCapability(restart) => Some(restart),
            _ => None,
        })
        .expect("graceful restart said");
    assert!(
        restart.restart(),
        "the R bit: forwarding was kept over our restart"
    );
    assert_eq!(restart.time(), 120);
    assert!(
        restart
            .address_families()
            .iter()
            .all(GracefulRestartAddressFamily::forwarding_state)
    );
    let fresh = Session::new(settings()).open();
    let BgpMessage::Open(fresh) = fresh else {
        panic!("an OPEN")
    };
    let probe = Session::new(Settings {
        as_number: number(65100),
        router_id: Ipv4Addr::new(1, 1, 1, 1),
        ..settings()
    });
    assert!(
        probe.agree(&fresh).is_ok(),
        "our own OPEN offers all that is asked of a peer"
    );
}

#[tokio::test]
async fn a_session_comes_up_with_the_shorter_hold_and_hears_routes() {
    let (mut speaker, mut leaf, agreed) = establish(settings()).await;
    assert_eq!(agreed.peer_as, number(65201));
    assert_eq!(agreed.hold, Some(Duration::from_secs(3)));
    let next_hop: Ipv6Addr = "fe80::1".parse().expect("an address");
    let leaf_own = Own {
        as_number: number(65201),
        endpoint: EndpointAddress::new(Ipv4Addr::new(10, 255, 0, 1)).expect("an endpoint"),
        router: RouterAddress::new([2, 0, 0, 0, 0, 1]),
    };
    leaf.send(announce_endpoint(leaf_own, next_hop)).await;
    let Some(Event::Heard(Heard::Changes(changes))) = speaker.events.recv().await else {
        panic!("heard")
    };
    assert_eq!(
        changes,
        [Change::Endpoint {
            block: "10.255.0.1/32".parse().expect("a block"),
            way: Some(Way {
                next_hop,
                path_length: 1
            })
        }]
    );
    leaf.send(end_of_rib(Family::Ipv4)).await;
    leaf.send(end_of_rib(Family::Evpn)).await;
    assert_eq!(
        speaker.events.recv().await,
        Some(Event::Heard(Heard::EndOfRib(Family::Ipv4)))
    );
    assert_eq!(
        speaker.events.recv().await,
        Some(Event::Heard(Heard::EndOfRib(Family::Evpn)))
    );
    speaker
        .commands
        .send(Command::Send(vec![end_of_rib(Family::Evpn)]))
        .expect("sent");
    assert_eq!(leaf.next().await, Some(end_of_rib(Family::Evpn)));
}

#[tokio::test]
async fn a_route_refresh_asks_for_everything_again() {
    let (mut speaker, mut leaf, _) = establish(settings()).await;
    leaf.send(BgpMessage::RouteRefresh(BgpRouteRefreshMessage::new(
        AddressType::L2VpnBgpEvpn,
        RouteRefreshSubcode::NormalRequest,
    )))
    .await;
    assert_eq!(speaker.events.recv().await, Some(Event::Refresh));
}

#[tokio::test]
async fn a_peer_of_our_own_number_is_refused() {
    let (speaker, mut leaf) = start(settings());
    let Some(BgpMessage::Open(_)) = leaf.next().await else {
        panic!("an OPEN first")
    };
    leaf.send(leaf_open(65012, Ipv4Addr::new(10, 255, 1, 1), 9))
        .await;
    let Some(BgpMessage::Notification(BgpNotificationMessage::OpenMessageError(
        OpenMessageError::BadPeerAs { .. },
    ))) = leaf.next().await
    else {
        panic!("refused for its number")
    };
    assert!(matches!(
        speaker.ended.await.expect("ended"),
        Ended::WeNotified(_)
    ));
}

#[tokio::test]
async fn a_peer_without_evpn_is_refused() {
    let (speaker, mut leaf) = start(settings());
    let Some(BgpMessage::Open(_)) = leaf.next().await else {
        panic!("an OPEN first")
    };
    leaf.send(BgpMessage::Open(BgpOpenMessage::new(
        65201,
        9,
        Ipv4Addr::new(10, 255, 1, 1),
        vec![],
    )))
    .await;
    let Some(BgpMessage::Notification(BgpNotificationMessage::OpenMessageError(
        OpenMessageError::UnsupportedCapability { .. },
    ))) = leaf.next().await
    else {
        panic!("refused for what it lacks")
    };
    assert!(matches!(
        speaker.ended.await.expect("ended"),
        Ended::WeNotified(_)
    ));
}

#[tokio::test(start_paused = true)]
async fn a_silent_peer_ends_the_session_when_the_hold_time_runs_out() {
    let (speaker, mut leaf, _) = establish(settings()).await;
    let mut keepalives = 0;
    while let Some(message) = leaf.next().await {
        match message {
            BgpMessage::KeepAlive => keepalives += 1,
            BgpMessage::Notification(BgpNotificationMessage::HoldTimerExpiredError(_)) => break,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(
        keepalives >= 2,
        "keepalives every third of the hold time: {keepalives}"
    );
    assert!(matches!(
        speaker.ended.await.expect("ended"),
        Ended::WeNotified(_)
    ));
}

#[tokio::test]
async fn more_routes_than_allowed_end_the_session() {
    let (speaker, mut leaf, _) = establish(settings()).await;
    for n in 1..=4u8 {
        let own = Own {
            as_number: number(65201),
            endpoint: EndpointAddress::new(Ipv4Addr::new(10, 255, 0, n)).expect("an endpoint"),
            router: RouterAddress::new([2, 0, 0, 0, 0, n]),
        };
        leaf.send(announce_endpoint(
            own,
            "fe80::1".parse().expect("an address"),
        ))
        .await;
    }
    loop {
        match leaf.next().await {
            Some(BgpMessage::Notification(BgpNotificationMessage::CeaseError(
                CeaseError::MaximumNumberOfPrefixesReached { .. },
            ))) => break,
            Some(BgpMessage::KeepAlive) => {}
            other => panic!("expected the end for too many routes: {other:?}"),
        }
    }
    assert!(matches!(
        speaker.ended.await.expect("ended"),
        Ended::WeNotified(_)
    ));
}

#[tokio::test]
async fn a_notification_from_the_peer_ends_the_session() {
    let (speaker, mut leaf, _) = establish(settings()).await;
    let notification = BgpNotificationMessage::CeaseError(CeaseError::AdministrativeReset {
        value: Box::default(),
    });
    leaf.send(BgpMessage::Notification(notification.clone()))
        .await;
    assert_eq!(
        speaker.ended.await.expect("ended"),
        Ended::TheyNotified(notification)
    );
}

#[tokio::test]
async fn closing_says_so_to_the_peer() {
    let (speaker, mut leaf, _) = establish(settings()).await;
    speaker.commands.send(Command::Close).expect("sent");
    loop {
        match leaf.next().await {
            Some(BgpMessage::Notification(BgpNotificationMessage::CeaseError(
                CeaseError::AdministrativeShutdown { .. },
            ))) => {
                break;
            }
            Some(BgpMessage::KeepAlive) => {}
            other => panic!("expected a shutdown: {other:?}"),
        }
    }
    assert_eq!(speaker.ended.await.expect("ended"), Ended::Asked);
}

#[tokio::test]
async fn an_update_before_the_open_is_refused() {
    let (speaker, mut leaf) = start(settings());
    let Some(BgpMessage::Open(_)) = leaf.next().await else {
        panic!("an OPEN first")
    };
    leaf.send(end_of_rib(Family::Ipv4)).await;
    let Some(BgpMessage::Notification(BgpNotificationMessage::FiniteStateMachineError(_))) =
        leaf.next().await
    else {
        panic!("refused")
    };
    assert!(matches!(
        speaker.ended.await.expect("ended"),
        Ended::WeNotified(_)
    ));
}

#[test]
fn of_two_connections_the_one_opened_by_the_higher_identifier_stays() {
    assert!(keeps_the_one_it_opened(
        Ipv4Addr::new(10, 255, 0, 12),
        Ipv4Addr::new(10, 255, 0, 1)
    ));
    assert!(!keeps_the_one_it_opened(
        Ipv4Addr::new(10, 255, 0, 1),
        Ipv4Addr::new(10, 255, 0, 12)
    ));
}
