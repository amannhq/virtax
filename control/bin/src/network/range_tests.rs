use super::within_addresses;

#[test]
fn a_range_lies_within_the_addresses_machines_are_given_and_never_holds_the_gateway() {
    let addresses = "10.1.0.0/16";
    assert!(within_addresses("10.1.5.0/24", addresses));
    assert!(within_addresses("10.1.0.2/31", addresses));
    assert!(within_addresses("10.1.255.254/32", addresses));
    assert!(
        !within_addresses("10.1.0.0/24", addresses),
        "it holds the gateway, 10.1.0.1"
    );
    assert!(
        !within_addresses("10.1.0.1/32", addresses),
        "it is the gateway"
    );
    assert!(
        !within_addresses("10.1.255.255/32", addresses),
        "the last address is no machine's"
    );
    assert!(!within_addresses("10.2.0.0/24", addresses), "it is outside");
    assert!(
        !within_addresses("10.0.0.0/8", addresses),
        "it holds the whole block and more"
    );
}
