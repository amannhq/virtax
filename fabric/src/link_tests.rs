use super::*;

#[test]
fn a_router_advertisement_says_no_default_route_and_our_hardware_address() {
    let packet = advertisement([0x76, 0x4d, 0xea, 0x24, 0x4d, 0x10]);
    assert_eq!(packet[0], 134, "a router advertisement");
    assert_eq!(
        &packet[6..8],
        [0, 0],
        "a router lifetime of 0: no default router"
    );
    assert_eq!(
        &packet[16..18],
        [1, 1],
        "the source link-layer address option"
    );
    assert_eq!(&packet[18..], [0x76, 0x4d, 0xea, 0x24, 0x4d, 0x10]);
}

#[test]
fn the_switch_is_found_by_its_advertisement_from_a_link_local_address_not_ours() {
    let own: Ipv6Addr = "fe80::f051:afff:fee9:4128".parse().expect("an address");
    let switch: Ipv6Addr = "fe80::ac2c:9dff:fe45:d085".parse().expect("an address");
    let theirs = advertisement([2, 0, 0, 0, 0, 1]);
    assert_eq!(advertised_by(&theirs, switch, own), Some(switch));
    assert_eq!(
        advertised_by(&theirs, own, own),
        None,
        "our own advertisement"
    );
    assert_eq!(
        advertised_by(&theirs, "2001:db8::1".parse().expect("an address"), own),
        None,
        "not on the link"
    );
    let mut solicitation = theirs;
    solicitation[0] = 135;
    assert_eq!(
        advertised_by(&solicitation, switch, own),
        None,
        "not an advertisement"
    );
}

#[test]
fn the_link_local_address_is_read_from_the_kernel_s_list() {
    let list = "00000000000000000000000000000001 01 80 10 80       lo
fe80000000000000f051affffee94128 15 40 20 80    n2-up
20010db8000000000000000000000001 15 40 00 80    n2-up
fe8000000000000000000000000000aa 16 40 20 80   n2-up2";
    assert_eq!(
        link_local_in(list, &Link::new("n2-up")),
        Some("fe80::f051:afff:fee9:4128".parse().expect("an address"))
    );
    assert_eq!(
        link_local_in(list, &Link::new("n2-up2")),
        Some("fe80::aa".parse().expect("an address"))
    );
    assert_eq!(link_local_in(list, &Link::new("eth9")), None);
}

#[test]
fn of_two_connections_the_rule_keeps_ours_when_our_identifier_is_higher() {
    let mut connections = Connections::new(Ipv4Addr::new(10, 255, 0, 12));
    connections.add(1, Opened::ByUs);
    connections.add(2, Opened::ByThem);
    let switch = Ipv4Addr::new(10, 255, 0, 1);
    assert_eq!(connections.agreed(1, switch), [2]);
    assert_eq!(connections.agreed(2, switch), [2]);
}

#[test]
fn of_two_connections_the_rule_keeps_theirs_when_their_identifier_is_higher() {
    let mut connections = Connections::new(Ipv4Addr::new(10, 255, 0, 1));
    connections.add(1, Opened::ByUs);
    connections.add(2, Opened::ByThem);
    let switch = Ipv4Addr::new(10, 255, 1, 1);
    assert_eq!(connections.agreed(2, switch), [1]);
    assert_eq!(connections.agreed(1, switch), [1]);
}

#[test]
fn a_connection_agreed_beside_an_established_session_is_the_one_closed() {
    let mut connections = Connections::new(Ipv4Addr::new(10, 255, 0, 1));
    connections.add(1, Opened::ByUs);
    assert!(connections.up(1).is_empty());
    connections.add(2, Opened::ByThem);
    assert_eq!(connections.agreed(2, Ipv4Addr::new(10, 255, 1, 1)), [2]);
    assert!(!connections.ended(2), "not the session");
    assert!(connections.ended(1), "the session");
    assert_eq!(connections.session(), None);
}

#[tokio::test]
async fn a_check_is_heard_only_when_it_came_over_this_link() {
    let receiving = UdpSocket::bind("[::1]:0").await.expect("bound");
    hearing_hops(&receiving).expect("hop limits heard");
    let at = receiving.local_addr().expect("an address");
    let mut buffer = [0u8; 64];
    for (hops, came_over_this_link) in [(255, true), (254, false), (64, false)] {
        let sending = UdpSocket::bind("[::1]:0").await.expect("bound");
        socket2::SockRef::from(&sending)
            .set_unicast_hops_v6(hops)
            .expect("hops set");
        sending.send_to(&[1, 2, 3], at).await.expect("sent");
        let received = receive(&receiving, &mut buffer).await.expect("received");
        assert_eq!(received.length, 3);
        assert_eq!(received.hops, Some(i32::try_from(hops).expect("small")));
        assert_eq!(
            received.came_over_this_link(),
            came_over_this_link,
            "{hops}"
        );
    }
}
