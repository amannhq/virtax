use std::collections::BTreeMap;

use super::{Accounts, State, account, cost_of};
use crate::proto;
use crate::state::{Counted, LayerRef};

#[test]
fn a_count_says_how_many_rows_stand_for_each_value_and_forgets_one_at_zero() {
    let mut counted = Counted::<String>::default();
    counted.add("a".into());
    counted.add("a".into());
    counted.add("b".into());
    assert_eq!(
        (counted.count(&"a".into()), counted.count(&"b".into())),
        (2, 1)
    );
    counted.take(&"a".into());
    counted.take(&"b".into());
    assert_eq!(counted.count(&"a".into()), 1);
    assert!(!counted.holds(&"b".into()), "a value at zero is gone");
    assert_eq!(counted.len(), 1);
    counted.moved(Some("a".into()), Some("c".into()));
    assert_eq!(
        counted
            .values()
            .map(|(value, count)| (value.clone(), count))
            .collect::<Vec<_>>(),
        [(String::from("c"), 1)]
    );
}

#[test]
#[should_panic(expected = "no row stood for")]
fn a_count_taken_from_a_value_no_row_stood_for_is_a_fault() {
    Counted::<String>::default().take(&"a".into());
}

#[test]
fn what_the_writes_feed_is_what_the_rows_make_after_every_write_and_in_every_version() {
    let mut state = State::from(proto::State::default());
    let mut model: BTreeMap<String, String> = BTreeMap::new();
    let mut versions = Vec::new();
    let mut dice = 0x2545_f491_4f6c_dd1du64;
    let mut roll = |sides: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % sides
    };
    for step in 0..2_000u32 {
        let issuer = format!("i{}", roll(30));
        if roll(4) == 0 {
            state.delete::<Accounts>(&issuer);
            model.remove(&issuer);
        } else {
            let directory = format!("d{}", roll(5));
            let Ok(_) = state.put::<Accounts>(account(&issuer, &directory, 1));
            model.insert(issuer, directory);
        }
        let mut wanted = Counted::<String>::default();
        for directory in model.values() {
            wanted.add(directory.clone());
        }
        assert_eq!(state.derived().directories, wanted, "step {step}: fed");
        let taken_in = State::decode(&state.encode()).expect("read");
        assert_eq!(
            taken_in.derived(),
            state.derived(),
            "step {step}: built again"
        );
        if step % 250 == 0 {
            versions.push((state.clone(), wanted.clone(), step));
        }
    }
    for (version, wanted, step) in &versions {
        assert_eq!(
            version.derived().directories,
            *wanted,
            "the version held since step {step}"
        );
    }
}

#[test]
fn asking_a_count_reads_one_value_and_listing_it_walks_it() {
    let mut state = State::from(proto::State::default());
    for n in 0..20u8 {
        let Ok(_) = state.put::<Accounts>(account(&format!("i{n}"), &format!("d{}", n % 4), n));
    }
    let asked = cost_of(|| {
        assert_eq!(state.derived().directories.count(&"d1".into()), 5);
    });
    assert!(asked.fits(1, 0), "{asked:?}");
    let listed = cost_of(|| {
        assert_eq!(state.derived().directories.values().count(), 4);
    });
    assert!(!listed.fits(100, 0), "{listed:?}");
}

#[test]
fn no_layer_is_referenced_until_a_kind_that_refers_to_layers_feeds_them() {
    let state = State::from(proto::State::default());
    let disk = proto::StoredLayerName {
        name: Some(proto::stored_layer_name::Name::Disk("d".into())),
    };
    assert!(!state.derived().referenced(&disk));
    assert_eq!(LayerRef::of(&disk), Some(LayerRef::Disk("d".into())));
    assert_eq!(LayerRef::of(&proto::StoredLayerName::default()), None);
    assert!(state.derived().layers().is_empty());
}
