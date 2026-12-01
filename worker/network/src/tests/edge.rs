use std::net::Ipv4Addr;
use std::time::Duration;

use aya::Ebpf;
use aya::maps::Map;
use aya::programs::tc::TcAttachType;
use virtax_network_maps::{self as maps, Address, MOST_BLOCKS, names};

use super::{
    GATEWAY, attached, isolated, kernel_name, programs, read, receive, routes, tap, udp_frame,
};
use crate::netlink::{Change, Netlink};
use crate::network::table;
use crate::{
    Block, CardName, Edge, Error, Network, PublicRoute, Routes, Settings, TUNNEL, Target,
    Transport, system,
};

const PUBLIC: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 10);
const MACHINE: Ipv4Addr = Ipv4Addr::new(10, 1, 2, 3);
const OTHER_MACHINE: Ipv4Addr = Ipv4Addr::new(10, 1, 2, 4);
const CALLER: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 9);
const STRANGER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 33);
const SHARED: [&str; 5] = [
    names::NETS,
    names::UNDERLAYS,
    names::SEEN,
    names::CONFIG,
    names::TRACE,
];

fn card(name: &str) -> CardName {
    Netlink::open()
        .expect("a netlink socket")
        .make_pair(name, &format!("{name}-p"))
        .expect("a card");
    name.parse().expect("a device name")
}

fn with_edge(mut settings: Settings, card: CardName) -> Settings {
    settings.edge = Some(Edge { card });
    settings
}

fn callers() -> Block {
    Block::new(Ipv4Addr::new(198, 51, 100, 0), 24).expect("a block")
}

fn public(port: u16, protocol: Transport, to: Target, from: Option<Vec<Block>>) -> PublicRoute {
    PublicRoute {
        address: PUBLIC,
        port,
        protocol,
        to,
        from,
    }
}

fn target(address: Ipv4Addr, port: u16) -> Target {
    Target { address, port }
}

fn key(address: Ipv4Addr, port: u16, protocol: u8) -> maps::PortKey {
    maps::PortKey {
        address: address.octets(),
        port: port.to_be_bytes(),
        protocol,
        _pad: 0,
    }
}

const NO_BLOCK: maps::Block = maps::Block {
    address: [0; 4],
    mask: [0; 4],
};

fn entry(to: Target, from: Option<Vec<maps::Block>>) -> maps::Public {
    let mut entry = maps::Public {
        address: to.address.octets(),
        port: to.port.to_be_bytes(),
        everyone: 1,
        count: 0,
        from: [NO_BLOCK; MOST_BLOCKS],
    };
    if let Some(blocks) = from {
        entry.everyone = 0;
        entry.count = u8::try_from(blocks.len()).expect("few");
        entry.from[..blocks.len()].copy_from_slice(&blocks);
    }
    entry
}

fn back(port: u16) -> maps::Back {
    maps::Back {
        address: PUBLIC.octets(),
        port: port.to_be_bytes(),
        _pad: [0; 2],
    }
}

fn edge(network: &mut Network) -> &mut Ebpf {
    network.edge.as_mut().expect("the edge is loaded")
}

fn sorted<V: aya::Pod>(network: &mut Network, name: &'static str) -> Vec<(maps::PortKey, V)> {
    let mut entries: Vec<(maps::PortKey, V)> = table::<maps::PortKey, V>(edge(network), name)
        .expect("the map")
        .iter()
        .collect::<Result<_, _>>()
        .expect("the map can be read");
    entries.sort_unstable_by_key(|(key, _)| (key.address, key.port, key.protocol));
    entries
}

fn map_id(ebpf: &Ebpf, name: &str) -> u32 {
    match ebpf.map(name) {
        Some(Map::HashMap(data) | Map::Array(data)) => data.info().expect("the map's info").id(),
        _ => unreachable!("{name} is a hash map or an array"),
    }
}

#[test]
#[ignore = "needs CAP_NET_ADMIN and CAP_BPF: ./check runs it with sudo"]
fn an_edge_runs_back_out_before_from_other_hosts_and_at_the_edge_on_its_card_with_the_same_maps() {
    isolated("edge-open", |settings| {
        let pins = settings.pins.clone();
        let card = card("vx-edge");
        let mut network = Network::open(with_edge(settings, card)).expect("the network opens");
        let tunnel = system::index(TUNNEL).expect("the tunnel");
        let index = system::index("vx-edge").expect("the card");
        assert_eq!(
            attached(tunnel, TcAttachType::Ingress),
            [kernel_name("back_out"), kernel_name("from_other_hosts")]
        );
        assert_eq!(
            attached(index, TcAttachType::Ingress),
            [kernel_name("at_the_edge")]
        );
        for name in ["at_the_edge", "back_out", names::PUBLIC, names::BACK] {
            assert!(pins.join(name).exists(), "{name} is pinned");
        }

        for name in SHARED {
            assert_eq!(
                map_id(&network.ebpf, name),
                map_id(edge(&mut network), name),
                "{name} is one map"
            );
        }
        let net = maps::Net {
            network: 7,
            at: 1,
            place: 42,
            kind: maps::place::HERE,
            moved: 0,
            _pad: [0; 2],
        };
        table::<Address, maps::Net>(&mut network.ebpf, names::NETS)
            .expect("the worker's map")
            .insert(&MACHINE.octets(), &net, 0)
            .expect("written");
        let seen = table::<Address, maps::Net>(edge(&mut network), names::NETS)
            .expect("the edge's map")
            .get(&MACHINE.octets(), 0)
            .expect("the edge sees what the worker wrote");
        assert_eq!(seen, net);
        let config = aya::maps::Array::<_, maps::Config>::try_from(
            edge(&mut network)
                .map_mut(names::CONFIG)
                .expect("the configuration"),
        )
        .expect("an array")
        .get(&0, 0)
        .expect("the configuration can be read");
        assert_eq!((config.gateway, config.tunnel), (GATEWAY.octets(), tunnel));
    });
}

#[test]
#[ignore = "needs CAP_NET_ADMIN and CAP_BPF: ./check runs it with sudo"]
fn reopening_keeps_the_edge_in_order_moves_it_to_a_new_card_and_takes_it_away_without_one() {
    isolated("edge-reopen", |settings| {
        let pins = settings.pins.clone();
        let first = card("vx-edge-a");
        let second = card("vx-edge-b");
        let mut network =
            Network::open(with_edge(settings.clone(), first.clone())).expect("the network opens");
        let machine = tap("vx-reopen-e");
        network.tap(&machine, MACHINE).expect("the tap");
        let mut given = routes(&machine);
        given.public = vec![public(443, Transport::Tcp, target(MACHINE, 8443), None)];
        network.apply(&given).expect("apply");
        let tunnel = system::index(TUNNEL).expect("the tunnel");
        let a = system::index("vx-edge-a").expect("a card");
        let b = system::index("vx-edge-b").expect("a card");
        let hooks = [(tunnel, TcAttachType::Ingress), (a, TcAttachType::Ingress)];
        let before = programs(&hooks);
        drop(network);
        assert_eq!(programs(&hooks), before);

        let mut network =
            Network::open(with_edge(settings.clone(), first)).expect("the network opens again");
        let after = programs(&hooks);
        assert_eq!(after.len(), 3);
        assert!(after.iter().zip(&before).all(|(new, old)| new != old));
        assert_eq!(
            attached(tunnel, TcAttachType::Ingress),
            [kernel_name("back_out"), kernel_name("from_other_hosts")]
        );
        assert_eq!(
            sorted::<maps::Public>(&mut network, names::PUBLIC).len(),
            1,
            "the public ports outlive the program"
        );
        drop(network);

        let network =
            Network::open(with_edge(settings.clone(), second)).expect("the network opens on b");
        assert!(attached(a, TcAttachType::Ingress).is_empty());
        assert_eq!(
            attached(b, TcAttachType::Ingress),
            [kernel_name("at_the_edge")]
        );
        assert_eq!(
            attached(tunnel, TcAttachType::Ingress),
            [kernel_name("back_out"), kernel_name("from_other_hosts")]
        );
        drop(network);

        let mut network = Network::open(settings).expect("the network opens without an edge");
        assert!(network.edge.is_none());
        assert!(attached(b, TcAttachType::Ingress).is_empty());
        assert_eq!(
            attached(tunnel, TcAttachType::Ingress),
            [kernel_name("from_other_hosts")]
        );
        for name in ["at_the_edge", "back_out", names::PUBLIC, names::BACK] {
            assert!(!pins.join(name).exists(), "{name} is gone");
        }
        given.public.clear();
        network.apply(&given).expect("apply without public ports");
    });
}

#[test]
#[ignore = "needs CAP_NET_ADMIN and CAP_BPF: ./check runs it with sudo"]
fn apply_brings_the_public_ports_and_their_way_back_to_the_routes_given() {
    isolated("edge-apply", |settings| {
        let card = card("vx-edge");
        let mut network = Network::open(with_edge(settings, card)).expect("the network opens");
        let machine = tap("vx-apply-e");
        network.tap(&machine, MACHINE).expect("the tap");
        let mut given = routes(&machine);
        given.public = vec![
            public(443, Transport::Tcp, target(MACHINE, 8443), None),
            public(
                53,
                Transport::Udp,
                target(OTHER_MACHINE, 5353),
                Some(vec![
                    Block::new(Ipv4Addr::new(198, 51, 100, 77), 24).expect("a block"),
                    Block::new(STRANGER, 32).expect("a block"),
                ]),
            ),
            public(22, Transport::Tcp, target(MACHINE, 22), Some(vec![])),
        ];
        network.apply(&given).expect("apply");
        let callers = maps::Block {
            address: [198, 51, 100, 0],
            mask: [255, 255, 255, 0],
        };
        let stranger = maps::Block {
            address: STRANGER.octets(),
            mask: [255; 4],
        };
        assert_eq!(
            sorted::<maps::Public>(&mut network, names::PUBLIC),
            [
                (
                    key(PUBLIC, 22, maps::protocol::TCP),
                    entry(target(MACHINE, 22), Some(vec![]))
                ),
                (
                    key(PUBLIC, 53, maps::protocol::UDP),
                    entry(target(OTHER_MACHINE, 5353), Some(vec![callers, stranger]))
                ),
                (
                    key(PUBLIC, 443, maps::protocol::TCP),
                    entry(target(MACHINE, 8443), None)
                ),
            ]
        );
        assert_eq!(
            sorted::<maps::Back>(&mut network, names::BACK),
            [
                (key(MACHINE, 22, maps::protocol::TCP), back(22)),
                (key(MACHINE, 8443, maps::protocol::TCP), back(443)),
                (key(OTHER_MACHINE, 5353, maps::protocol::UDP), back(53)),
            ]
        );

        given.public.remove(1);
        given.public[0] = public(
            443,
            Transport::Tcp,
            target(MACHINE, 9443),
            Some(vec![self::callers()]),
        );
        network.apply(&given).expect("apply again");
        let changed = [
            (
                key(PUBLIC, 22, maps::protocol::TCP),
                entry(target(MACHINE, 22), Some(vec![])),
            ),
            (
                key(PUBLIC, 443, maps::protocol::TCP),
                entry(target(MACHINE, 9443), Some(vec![callers])),
            ),
        ];
        let way_back = [
            (key(MACHINE, 22, maps::protocol::TCP), back(22)),
            (key(MACHINE, 9443, maps::protocol::TCP), back(443)),
        ];
        assert_eq!(sorted::<maps::Public>(&mut network, names::PUBLIC), changed);
        assert_eq!(sorted::<maps::Back>(&mut network, names::BACK), way_back);

        let mut crowded = given.clone();
        crowded.public[1].from = Some(vec![self::callers(); MOST_BLOCKS + 1]);
        assert!(matches!(
            network.apply(&crowded),
            Err(Error::Blocks {
                blocks: 17,
                port: 22,
                ..
            })
        ));
        let mut twice = given.clone();
        twice
            .public
            .push(public(8080, Transport::Tcp, target(MACHINE, 9443), None));
        assert!(matches!(
            network.apply(&twice),
            Err(Error::TargetTwice { port: 9443, .. })
        ));
        twice.public[2] = public(443, Transport::Tcp, target(MACHINE, 80), None);
        assert!(matches!(
            network.apply(&twice),
            Err(Error::PublicTwice { port: 443, .. })
        ));
        assert_eq!(sorted::<maps::Public>(&mut network, names::PUBLIC), changed);
        assert_eq!(sorted::<maps::Back>(&mut network, names::BACK), way_back);

        given.public.clear();
        network.apply(&given).expect("apply with no public port");
        assert!(sorted::<maps::Public>(&mut network, names::PUBLIC).is_empty());
        assert!(sorted::<maps::Back>(&mut network, names::BACK).is_empty());
    });
}

#[test]
#[ignore = "needs CAP_NET_ADMIN and CAP_BPF: ./check runs it with sudo"]
fn public_ports_without_an_edge_are_an_error_and_change_nothing() {
    isolated("edge-none", |settings| {
        let mut network = Network::open(settings).expect("the network opens");
        assert!(network.edge.is_none());
        let machine = tap("vx-none-e");
        network.tap(&machine, MACHINE).expect("the tap");
        let mut given = routes(&machine);
        given.public = vec![public(443, Transport::Tcp, target(MACHINE, 8443), None)];
        assert!(matches!(network.apply(&given), Err(Error::NoEdge)));
        assert!(read::<Address, maps::Net>(&mut network, names::NETS).is_empty());
    });
}

#[test]
#[ignore = "needs CAP_NET_ADMIN and CAP_BPF: ./check runs it with sudo"]
fn remove_takes_the_edge_away_and_leaves_the_card() {
    isolated("edge-remove", |settings| {
        let pins = settings.pins.clone();
        let card = card("vx-edge");
        let mut network = Network::open(with_edge(settings, card)).expect("the network opens");
        let machine = tap("vx-remove-e");
        network.tap(&machine, MACHINE).expect("the tap");
        let mut given = routes(&machine);
        given.public = vec![public(443, Transport::Tcp, target(MACHINE, 8443), None)];
        network.apply(&given).expect("apply");
        network.remove().expect("remove");
        let index = system::index("vx-edge").expect("the card stays");
        assert!(attached(index, TcAttachType::Ingress).is_empty());
        assert_eq!(system::index(TUNNEL), None);
        assert!(!pins.exists());
    });
}

#[test]
#[ignore = "needs CAP_NET_ADMIN and CAP_BPF: ./check runs it with sudo"]
fn what_arrives_at_a_public_port_reaches_the_machine_here_with_the_callers_address() {
    isolated("edge-carry", |settings| {
        let name = tap("vx-card-e");
        system::make_tap(&name).expect("a card");
        let card = system::queue(&name).expect("a queue of the card");
        let index = system::index(name.as_str()).expect("the card");
        Netlink::open()
            .expect("a netlink socket")
            .set(index, Change::Up)
            .expect("the card up");
        let settings = with_edge(settings, name.as_str().parse().expect("a device name"));
        let mut network = Network::open(settings).expect("the network opens");
        let machine = tap("vx-carry-e");
        network.tap(&machine, MACHINE).expect("the tap");
        let mut given: Routes = routes(&machine);
        given.public = vec![public(
            7777,
            Transport::Udp,
            target(MACHINE, 9999),
            Some(vec![callers()]),
        )];
        network.apply(&given).expect("apply");
        let queue = system::queue(&machine).expect("a queue of the tap, as a vmm opens it");

        let send = |from: Ipv4Addr, payload: &[u8]| {
            let frame = udp_frame((from, 40000), (PUBLIC, 7777), payload);
            std::io::Write::write_all(&mut &card, &frame).expect("the caller sends");
        };
        let seen = (0..15)
            .find_map(|_| {
                send(CALLER, b"to the public port");
                receive(&queue, Duration::from_millis(200), |seen| {
                    seen.to == (MACHINE, 9999)
                })
            })
            .expect("the machine hears the caller");
        assert_eq!(seen.from, CALLER);
        assert_eq!(seen.destination, maps::hardware(MACHINE.octets()));
        assert_eq!(seen.source, maps::hardware(GATEWAY.octets()));
        assert_eq!(seen.payload, b"to the public port");

        send(STRANGER, b"from a stranger");
        assert!(
            receive(&queue, Duration::from_millis(500), |seen| seen.from
                == STRANGER)
            .is_none(),
            "a caller outside the blocks is not let in"
        );
    });
}
