use super::*;

#[test]
fn the_node_is_found_by_its_address_or_its_name() {
    assert_eq!(
        node_address("192.0.2.12"),
        Some(Ipv4Addr::new(192, 0, 2, 12))
    );
    assert_eq!(node_address("localhost"), Some(Ipv4Addr::LOCALHOST));
    assert_eq!(node_address("no-such-node.invalid"), None);
}
