use std::num::NonZeroU32;

use bytes::BytesMut;
use netgauze_bgp_pkt::codec::BgpCodec;
use netgauze_bgp_pkt::nlri::MacIpAdvertisement;
use tokio_util::codec::{Decoder, Encoder};

use super::*;

fn own() -> Own {
    Own {
        as_number: AsNumber::new(NonZeroU32::new(65012).expect("not zero")),
        endpoint: EndpointAddress::new(Ipv4Addr::new(10, 255, 0, 12)),
        router: RouterAddress::new([0x76, 0x4d, 0xea, 0x24, 0x4d, 0x10]),
    }
}

fn bytes(message: BgpMessage) -> Vec<u8> {
    let mut buffer = BytesMut::new();
    BgpCodec::new(true)
        .encode(message, &mut buffer)
        .expect("written");
    buffer.to_vec()
}

fn read(wire: &[u8]) -> BgpMessage {
    let mut buffer = BytesMut::from(wire);
    BgpCodec::new(true)
        .decode(&mut buffer)
        .expect("readable")
        .expect("whole")
        .0
}

fn hex(text: &str) -> Vec<u8> {
    let text: String = text.split_whitespace().collect();
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
        .collect()
}

const MARKER: &str = "ffffffffffffffffffffffffffffffff";

fn prefix(block: &str, vni: u32, mark: u16, targets: &[&str]) -> Prefix {
    Prefix {
        mark: Mark::new(mark),
        vni: Vni::new(vni).expect("a VNI"),
        block: block.parse().expect("a block"),
        targets: targets
            .iter()
            .map(|target| target.parse().expect("a target"))
            .collect(),
    }
}

#[test]
fn the_endpoint_is_written_as_a_switch_took_it() {
    let next_hop: Ipv6Addr = "fe80::f051:afff:fee9:4128".parse().expect("an address");
    let expected = hex(&format!(
        "{MARKER} 0041 02 0000 002a
         40010100 4002060201 0000fdf4
         800e1a 0001 01 10 fe80000000000000f051affffee94128 00 20 0aff000c"
    ));
    assert_eq!(bytes(announce_endpoint(own(), next_hop)), expected);
}

#[test]
fn a_prefix_route_is_written_as_a_switch_took_it() {
    let expected = hex(&format!(
        "{MARKER} 006f 02 0000 0058
         40010100 4002060201 0000fdf4
         800e2d 0019 46 04 0aff000c 00
             05 22 0001 0aff000c 0001 00000000000000000000 00000000 18 0a320800 00000000 0003e9
         c01018 0002fe4c000003e9 030c000000000008 0603764dea244d10"
    ));
    let written = announce(own(), &[prefix("10.50.8.0/24", 1001, 1, &["65100:1001"])]);
    assert_eq!(
        written.into_iter().map(bytes).collect::<Vec<_>>(),
        [expected]
    );
}

#[test]
fn routes_with_the_same_targets_share_updates_of_at_most_a_hundred() {
    let mut prefixes: Vec<Prefix> = (0..250u32)
        .map(|n| {
            prefix(
                &format!("10.50.{}.{}/32", n / 256, n % 256),
                1001,
                1,
                &["65100:1001"],
            )
        })
        .collect();
    prefixes.push(prefix("10.60.0.0/24", 1002, 2, &["65100:1002"]));
    let written = announce(own(), &prefixes);
    let sizes: Vec<usize> = written
        .iter()
        .map(|message| match message {
            BgpMessage::Update(update) => update
                .path_attributes()
                .iter()
                .find_map(|attribute| match attribute.value() {
                    PathAttributeValue::MpReach(MpReach::L2Evpn { nlri, .. }) => Some(nlri.len()),
                    _ => None,
                })
                .expect("routes"),
            other => panic!("not an update: {other:?}"),
        })
        .collect();
    assert_eq!(sizes, [100, 100, 50, 1]);
    for message in written {
        assert!(bytes(message).len() <= 4096, "a message fits in 4096 bytes");
    }
}

#[test]
fn a_route_target_is_read_in_both_forms() {
    assert_eq!(
        "65000:10042".parse(),
        Ok(RouteTarget::TwoOctetAs {
            asn: 65000,
            number: 10042
        })
    );
    assert_eq!(
        "4200001021:7".parse(),
        Ok(RouteTarget::FourOctetAs {
            asn: 4_200_001_021,
            number: 7
        })
    );
    for wrong in ["65000", "4200001021:70000", "a:1", "1:2:3", ""] {
        assert!(wrong.parse::<RouteTarget>().is_err(), "{wrong}");
    }
}

#[test]
fn a_vni_is_never_zero_and_never_wider_than_24_bits() {
    assert!(Vni::new(0).is_err());
    assert!(Vni::new(0x0100_0000).is_err());
    assert_eq!(Vni::new(0x00FF_FFFF).map(Vni::get), Ok(0x00FF_FFFF));
}

fn update_of(message: BgpMessage) -> BgpUpdateMessage {
    match read(&bytes(message)) {
        BgpMessage::Update(update) => update,
        other => panic!("not an update: {other:?}"),
    }
}

fn leaf_route(route: L2EvpnRoute, path: Vec<u32>, targets: &[&str]) -> BgpMessage {
    let mut communities: Vec<ExtendedCommunity> = targets
        .iter()
        .map(|target| target.parse::<RouteTarget>().expect("a target").community())
        .collect();
    communities.push(ExtendedCommunity::Evpn(
        EvpnExtendedCommunity::EvpnRoutersMac {
            mac: MacAddress::new([0xa6, 0x51, 0x0a, 0xb2, 0x33, 0xe2]),
        },
    ));
    update(vec![
        attribute(false, true, PathAttributeValue::Origin(Origin::IGP)),
        attribute(
            false,
            true,
            PathAttributeValue::AsPath(AsPath::As4PathSegments(
                vec![As4PathSegment::new(AsPathSegmentType::AsSequence, path)].into(),
            )),
        ),
        attribute(
            true,
            false,
            PathAttributeValue::MpReach(MpReach::L2Evpn {
                next_hop: IpAddr::V4(Ipv4Addr::new(10, 255, 0, 1)),
                nlri: vec![L2EvpnAddress::new(None, route)].into(),
            }),
        ),
        attribute(
            true,
            true,
            PathAttributeValue::ExtendedCommunities(ExtendedCommunities::new(communities)),
        ),
    ])
}

fn host_route(label2: Option<u32>) -> L2EvpnRoute {
    L2EvpnRoute::MacIpAdvertisement(MacIpAdvertisement::new(
        RouteDistinguisher::Ipv4Administrator {
            ip: Ipv4Addr::new(10, 255, 0, 1),
            number: 3,
        },
        EthernetSegmentIdentifier::new([0; 10]),
        EthernetTag::new(0),
        MacAddress::new([0x02, 0xb5, 0x3a, 0xe7, 0xd1, 0xc7]),
        Some(IpAddr::V4(Ipv4Addr::new(10, 60, 1, 10))),
        Vni::new(2001).expect("a VNI").label(),
        label2.map(|vni| Vni::new(vni).expect("a VNI").label()),
    ))
}

#[test]
fn a_host_route_is_taken_by_its_second_number() {
    let heard = hear(
        &update_of(leaf_route(
            host_route(Some(1001)),
            vec![65201, 65100],
            &["65100:2001", "65100:1001"],
        )),
        own().as_number,
    );
    let Heard::Changes(changes) = heard else {
        panic!("changes: {heard:?}")
    };
    let [
        Change::Evpn {
            reach: Some(reach), ..
        },
    ] = changes.as_slice()
    else {
        panic!("one route: {changes:?}")
    };
    assert_eq!(
        reach.block,
        "10.60.1.10/32".parse::<Ipv4Net>().expect("a block")
    );
    assert_eq!(reach.vni.get(), 1001);
    assert_eq!(reach.endpoint, Ipv4Addr::new(10, 255, 0, 1));
    assert_eq!(reach.router.to_string(), "a6:51:0a:b2:33:e2");
    assert!(
        reach
            .targets
            .contains(&"65100:1001".parse().expect("a target"))
    );
}

#[test]
fn a_host_route_with_one_number_is_passed_over() {
    let heard = hear(
        &update_of(leaf_route(host_route(None), vec![65100], &["65100:2001"])),
        own().as_number,
    );
    assert_eq!(
        heard,
        Heard::Changes(vec![Change::Evpn {
            key: EvpnKey::Host {
                distinguisher: Distinguisher::Ipv4 {
                    address: Ipv4Addr::new(10, 255, 0, 1),
                    number: 3
                },
                router: RouterAddress([0x02, 0xb5, 0x3a, 0xe7, 0xd1, 0xc7]),
                address: Ipv4Addr::new(10, 60, 1, 10),
            },
            reach: None,
        }])
    );
}

#[test]
fn a_route_whose_path_holds_our_own_number_is_not_taken() {
    let route = L2EvpnRoute::IpPrefixRoute(L2EvpnIpPrefixRoute::V4(L2EvpnIpv4PrefixRoute::new(
        RouteDistinguisher::Ipv4Administrator {
            ip: Ipv4Addr::new(10, 255, 0, 1),
            number: 2,
        },
        EthernetSegmentIdentifier::new([0; 10]),
        EthernetTag::new(0),
        "10.60.1.0/24".parse().expect("a block"),
        Ipv4Addr::UNSPECIFIED,
        Vni::new(1001).expect("a VNI").label(),
    )));
    let heard = hear(
        &update_of(leaf_route(
            route,
            vec![65201, 65012, 65100],
            &["65100:1001"],
        )),
        own().as_number,
    );
    let Heard::Changes(changes) = heard else {
        panic!("changes: {heard:?}")
    };
    assert!(
        matches!(changes.as_slice(), [Change::Evpn { reach: None, .. }]),
        "{changes:?}"
    );
}

#[test]
fn an_endpoint_is_learned_with_its_link_local_next_hop() {
    let next_hop: Ipv6Addr = "fe80::44fb:faff:fe21:d50c".parse().expect("an address");
    let leaf = Own {
        as_number: AsNumber::new(NonZeroU32::new(65100).expect("not zero")),
        endpoint: EndpointAddress::new(Ipv4Addr::new(10, 255, 0, 1)),
        router: own().router,
    };
    let heard = hear(
        &update_of(announce_endpoint(leaf, next_hop)),
        own().as_number,
    );
    assert_eq!(
        heard,
        Heard::Changes(vec![Change::Endpoint {
            block: "10.255.0.1/32".parse().expect("a block"),
            way: Some(Way {
                next_hop,
                path_length: 1
            }),
        }])
    );
}

#[test]
fn end_of_rib_is_told_apart_for_each_family() {
    assert_eq!(
        hear(&update_of(end_of_rib(Family::Ipv4)), own().as_number),
        Heard::EndOfRib(Family::Ipv4)
    );
    assert_eq!(
        hear(&update_of(end_of_rib(Family::Evpn)), own().as_number),
        Heard::EndOfRib(Family::Evpn)
    );
}

#[test]
fn a_withdrawn_prefix_route_is_heard_as_gone() {
    let withdrawn = withdraw(
        own().endpoint,
        &[prefix("10.50.8.20/32", 1001, 1, &["65100:1001"])],
    );
    let [message] = <[BgpMessage; 1]>::try_from(withdrawn).expect("one update");
    let heard = hear(
        &update_of(message),
        AsNumber::new(NonZeroU32::new(65100).expect("not zero")),
    );
    assert_eq!(
        heard,
        Heard::Changes(vec![Change::Evpn {
            key: EvpnKey::Prefix {
                distinguisher: Distinguisher::Ipv4 {
                    address: Ipv4Addr::new(10, 255, 0, 12),
                    number: 1
                },
                block: "10.50.8.20/32".parse().expect("a block"),
            },
            reach: None,
        }])
    );
}
