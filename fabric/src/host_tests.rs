use super::*;

#[test]
fn a_route_of_ours_carries_our_protocol_and_our_metric_and_only_such_are_read_back() {
    let ours = KernelTable::message("10.255.0.1/32".parse().expect("a block"));
    assert_eq!(ours.header.protocol, RouteProtocol::Other(PROTOCOL));
    assert_eq!(ours.header.table, MAIN);
    assert!(ours.attributes.contains(&RouteAttribute::Priority(METRIC)));
    assert!(is_ours(&ours));
    let mut operators = ours.clone();
    operators
        .attributes
        .retain(|attribute| !matches!(attribute, RouteAttribute::Priority(_)));
    assert!(!is_ours(&operators), "an operator's route of metric 0");
    let mut other_protocol = ours.clone();
    other_protocol.header.protocol = RouteProtocol::Boot;
    assert!(!is_ours(&other_protocol));
    let mut other_table = ours;
    other_table.header.table = 100;
    assert!(!is_ours(&other_table));
}
