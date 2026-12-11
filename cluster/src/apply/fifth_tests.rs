//! What the fifth rules decide by a machine's own disks and by key where
//! the order the volumes were listed in decided below them.

use super::*;
use crate::proto::chain_layer::Is;

fn volume(name: &str, open: Option<&str>, held: Option<&str>) -> proto::Volume {
    proto::Volume {
        name: String::from(name),
        chain: vec![proto::ChainLayer {
            layer: String::from("shared"),
            is: Is::Frozen as i32,
        }],
        open: open.map(String::from),
        held: held.map(String::from),
        ..Default::default()
    }
}

fn at(rules: u32, volumes: Vec<proto::Volume>) -> State {
    crate::apply::state_of(
        State::from(proto::State {
            rules,
            ..Default::default()
        }),
        volumes,
        Vec::new(),
    )
}

/// A machine whose boot disk d-b is open on w2 and whose other disk d-a is
/// open on w1 and held by w3, the volumes listed d-a then d-b: below the
/// fifth rules the first listed decides, from them the boot disk.
#[test]
fn where_a_machine_goes_is_said_by_its_boot_disk_first_from_the_fifth_rules() {
    let volumes = || {
        vec![
            volume("d-a", Some("w1"), Some("w3")),
            volume("d-b", Some("w2"), Some("w2")),
        ]
    };
    let disks = ["d-b", "d-a"];
    let fourth = at(4, volumes());
    assert_eq!(place::where_open(&fourth, disks).as_deref(), Some("w1"));
    assert_eq!(
        place::where_held(&fourth, disks),
        Some((String::from("d-a"), String::from("w3")))
    );
    let fifth = at(5, volumes());
    assert_eq!(place::where_open(&fifth, disks).as_deref(), Some("w2"));
    assert_eq!(
        place::where_held(&fifth, disks),
        Some((String::from("d-b"), String::from("w2")))
    );
}

fn empty_refused(mut state: State) -> String {
    let outcome = apply_to(
        &mut state,
        proto::Change {
            change: Some(Change::Reported(proto::Reported {
                reported: Some(proto::reported::Reported::Empty(String::from("shared"))),
                ..Default::default()
            })),
        },
    );
    let Outcome::Refused(refusal) = outcome else {
        panic!("refused: {outcome:?}");
    };
    proto::Malformed::decode(refusal.detail.as_slice())
        .expect("a malformed report")
        .what
}

/// Two disks stand on the layer an empty report names, d-b held by w1
/// listed before d-a open on w2: below the fifth rules the first listed
/// decides the refusal, from them the first by key.
#[test]
fn an_empty_layer_is_refused_for_the_first_of_its_disks_by_key_from_the_fifth_rules() {
    let volumes = || {
        vec![
            volume("d-b", None, Some("w1")),
            volume("d-a", Some("w2"), None),
        ]
    };
    assert_eq!(
        empty_refused(at(4, volumes())),
        "a layer that no worker still holds: its holder may push writes for it"
    );
    assert_eq!(
        empty_refused(at(5, volumes())),
        "a layer that no open volume has"
    );
}

/// A range that overlaps two networks' ranges, the networks made net_z
/// then net_a: below the fifth rules the refusal names the one made first,
/// from them the first by key.
#[test]
fn a_range_taken_by_several_networks_names_the_first_by_key_from_the_fifth_rules() {
    let network = |id: &str, range: &str| model::Network {
        id: String::from(id),
        range: Some(String::from(range)),
        ..Default::default()
    };
    let named = |rules: u32| -> Option<String> {
        let mut state = State::from(proto::State {
            rules,
            ..Default::default()
        });
        for made in [
            network("net_z", "10.0.0.0/16"),
            network("net_a", "10.0.0.0/24"),
        ] {
            let Ok(_) = state.put::<crate::state::Networks>(made);
        }
        range_free(&state, "10.0.0.0/20")
            .err()
            .and_then(|refusal| refusal.decode::<model::RangeTaken>().ok())
            .and_then(|taken| taken.network)
    };
    assert_eq!(named(4).as_deref(), Some("net_z"));
    assert_eq!(named(5).as_deref(), Some("net_a"));
}
