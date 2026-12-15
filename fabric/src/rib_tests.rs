use super::*;
use crate::wire::Distinguisher;

fn own() -> EndpointAddress {
    EndpointAddress::new(Ipv4Addr::new(10, 255, 0, 12)).expect("an endpoint")
}

fn link(name: &str) -> Link {
    Link::new(name)
}

fn endpoint(block: &str, next_hop: &str, path_length: usize) -> Change {
    Change::Endpoint {
        block: block.parse().expect("a block"),
        way: Some(Way {
            next_hop: next_hop.parse().expect("an address"),
            path_length,
        }),
    }
}

fn prefix(block: &str, endpoint: [u8; 4], targets: &[&str]) -> Change {
    let block: Ipv4Net = block.parse().expect("a block");
    Change::Evpn {
        key: EvpnKey::Prefix {
            distinguisher: Distinguisher::Ipv4 {
                address: Ipv4Addr::from(endpoint),
                number: 1,
            },
            tag: 0,
            block,
        },
        reach: Some(Reach {
            block,
            vni: Vni::new(1001).expect("a VNI"),
            endpoint: Ipv4Addr::from(endpoint),
            router: RouterAddress::new([2, 0, 0, 0, 0, endpoint[3]]),
            targets: targets
                .iter()
                .map(|target| target.parse().expect("a target"))
                .collect(),
        }),
    }
}

fn network() -> Network {
    Network {
        vni: Vni::new(1001).expect("a VNI"),
        import: BTreeSet::from(["65100:1001".parse().expect("a target")]),
        range: "10.50.8.0/24".parse().expect("a block"),
    }
}

fn two_links() -> Rib {
    let mut rib = Rib::new(own());
    rib.session(&link("up1"), 4, true);
    rib.session(&link("up2"), 5, true);
    rib
}

#[test]
fn an_endpoint_is_reached_by_every_link_that_names_it_among_its_best() {
    let mut rib = two_links();
    rib.heard(
        &link("up1"),
        4,
        Heard::Changes(vec![endpoint("10.255.0.1/32", "fe80::1", 2)]),
    );
    rib.heard(
        &link("up2"),
        5,
        Heard::Changes(vec![endpoint("10.255.0.1/32", "fe80::2", 2)]),
    );
    rib.heard(
        &link("up1"),
        4,
        Heard::Changes(vec![endpoint("10.255.0.11/32", "fe80::1", 2)]),
    );
    rib.heard(
        &link("up2"),
        5,
        Heard::Changes(vec![endpoint("10.255.0.11/32", "fe80::2", 4)]),
    );
    let wanted = rib.wanted(&[]);
    let hops = |block: &str| wanted.endpoints[&block.parse::<Ipv4Net>().expect("a block")].clone();
    assert_eq!(hops("10.255.0.1/32").len(), 2, "both links, equally good");
    assert_eq!(
        hops("10.255.0.11/32"),
        Hops::from([(4, "fe80::1".parse().expect("an address"))]),
        "the shorter way only"
    );
}

#[test]
fn a_link_without_carrier_or_whose_check_failed_carries_nothing() {
    let mut rib = two_links();
    rib.heard(
        &link("up1"),
        4,
        Heard::Changes(vec![endpoint("10.255.0.1/32", "fe80::1", 2)]),
    );
    rib.heard(
        &link("up2"),
        5,
        Heard::Changes(vec![endpoint("10.255.0.1/32", "fe80::2", 2)]),
    );
    rib.carrier(&link("up1"), 4, false);
    assert_eq!(
        rib.wanted(&[]).endpoints.values().next().map(BTreeSet::len),
        Some(1)
    );
    rib.checked(&link("up2"), 5, false);
    assert!(rib.wanted(&[]).endpoints.is_empty(), "no link carries");
    rib.carrier(&link("up1"), 4, true);
    assert_eq!(
        rib.wanted(&[]).endpoints.values().next().map(BTreeSet::len),
        Some(1),
        "back with its carrier"
    );
}

#[test]
fn a_session_that_ends_takes_what_it_told_with_it() {
    let mut rib = two_links();
    rib.heard(
        &link("up1"),
        4,
        Heard::Changes(vec![endpoint("10.255.0.1/32", "fe80::1", 2)]),
    );
    rib.heard(
        &link("up1"),
        4,
        Heard::Changes(vec![prefix(
            "10.60.1.0/24",
            [10, 255, 0, 1],
            &["65100:1001"],
        )]),
    );
    rib.session(&link("up1"), 4, false);
    assert_eq!(
        rib.wanted(&[network()]),
        Wanted::default(),
        "with no session up, nothing is learned"
    );
}

#[test]
fn a_network_learns_what_it_imports_from_others_and_never_its_own() {
    let mut rib = two_links();
    rib.heard(
        &link("up1"),
        4,
        Heard::Changes(vec![
            prefix("10.60.1.0/24", [10, 255, 0, 1], &["65100:1001"]),
            prefix("10.60.1.0/24", [10, 255, 0, 2], &["65100:1001"]),
            prefix("10.70.1.0/24", [10, 255, 0, 1], &["65100:1003"]),
            prefix("10.50.8.0/24", [10, 255, 0, 11], &["65100:1001"]),
            prefix("10.50.8.20/32", [10, 255, 0, 11], &["65100:1001"]),
            prefix("10.61.0.0/24", [10, 255, 0, 12], &["65100:1001"]),
        ]),
    );
    let learned = rib.wanted(&[network()]).learned;
    let vni = Vni::new(1001).expect("a VNI");
    assert_eq!(
        learned.keys().copied().collect::<Vec<_>>(),
        [(vni, "10.60.1.0/24".parse().expect("a block"))]
    );
    assert_eq!(
        learned.values().next().map(BTreeSet::len),
        Some(2),
        "two endpoints reach it"
    );
}

#[test]
fn every_switch_has_said_all_only_with_both_families_on_every_link() {
    let mut rib = two_links();
    let links = [link("up1"), link("up2")];
    rib.heard(&links[0], 4, Heard::EndOfRib(Family::Ipv4));
    rib.heard(&links[0], 4, Heard::EndOfRib(Family::Evpn));
    rib.heard(&links[1], 5, Heard::EndOfRib(Family::Ipv4));
    assert!(!rib.all_said(&links));
    rib.heard(&links[1], 5, Heard::EndOfRib(Family::Evpn));
    assert!(rib.all_said(&links));
    rib.session(&links[1], 5, false);
    assert!(
        !rib.all_said(&links),
        "a session that ends has said nothing yet"
    );
}
