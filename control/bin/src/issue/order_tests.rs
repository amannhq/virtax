use super::*;
use virtax_cluster::proto::{Dns, Ingress, Learner, Listener, Member, Range, Zone, range::Held};

fn names() -> Vec<String> {
    vec![
        String::from("api.staging.virtax.dev"),
        String::from("app.staging.virtax.dev"),
    ]
}

fn ingress(health: Health) -> Member {
    let mut member = Member {
        node: Some(Learner {
            kind: Some(learner::Kind::Ingress(Ingress {
                name: String::from("ingress-0"),
                ..Default::default()
            })),
        }),
        ..Default::default()
    };
    member.set_health(health);
    member
}

fn zone() -> Zone {
    Zone {
        domain: String::from("staging.virtax.dev"),
        ..Default::default()
    }
}

fn listener() -> Listener {
    Listener {
        node: String::from("ingress-0"),
        dns: Some(Dns::default()),
    }
}

const DNS: configuration::Challenge = configuration::Challenge::Dns01;

#[test]
fn a_name_in_no_zone_is_not_ordered() {
    let state = State {
        members: vec![ingress(Health::Alive)],
        listeners: vec![listener()],
        ..Default::default()
    };
    assert!(!provable(&state, &names(), DNS));
}

#[test]
fn a_zone_with_no_live_dns_listener_is_not_ordered() {
    let mut state = State {
        zones: vec![zone()],
        members: vec![ingress(Health::Alive)],
        ..Default::default()
    };
    assert!(!provable(&state, &names(), DNS));
    state.listeners.push(listener());
    state.members = vec![ingress(Health::Dead)];
    assert!(!provable(&state, &names(), DNS));
}

#[test]
fn a_zone_and_a_live_dns_listener_are_ordered_once() {
    let state = State {
        zones: vec![zone()],
        members: vec![ingress(Health::Alive)],
        listeners: vec![listener()],
        ..Default::default()
    };
    assert!(provable(&state, &names(), DNS));
    assert!(due(true, false, None));
    assert!(due(true, false, Some(Duration::from_secs(1))));
}

#[test]
fn http_is_proven_only_with_a_live_ingress_node_that_holds_a_hosts_address() {
    let mut range = Range {
        held: vec![Held {
            address: String::from("10.20.63.101"),
            by: String::from("ingress-0"),
        }],
        ..Default::default()
    };
    let http = configuration::Challenge::Http01;
    let mut state = State {
        ranges: vec![range.clone()],
        members: vec![ingress(Health::Alive)],
        ..Default::default()
    };
    assert!(
        !provable(&state, &names(), http),
        "a ports range proves nothing"
    );
    range.set_use(RangeUse::Hosts);
    state.ranges = vec![range];
    assert!(provable(&state, &names(), http));
    state.members = vec![ingress(Health::Dead)];
    assert!(!provable(&state, &names(), http));
}

#[test]
fn a_failed_order_is_tried_again_after_the_hour_and_not_before() {
    assert!(!due(false, true, Some(Duration::from_secs(60))));
    assert!(!due(false, true, Some(AGAIN - Duration::from_secs(1))));
    assert!(due(false, true, Some(AGAIN)));
    assert!(!due(false, false, Some(AGAIN)));
}
