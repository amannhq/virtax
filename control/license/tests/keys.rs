mod sign;

use ed25519_dalek::VerifyingKey;
#[cfg(debug_assertions)]
use virtax_license::DEVELOPMENT;
use virtax_license::{KeyId, Keys};

#[test]
fn a_release_build_carries_key_1_alone() {
    let ids: Vec<KeyId> = Keys::RELEASE.keys().iter().map(|key| key.id).collect();
    assert_eq!(ids, [KeyId(1)]);
}

#[cfg(debug_assertions)]
#[test]
fn a_debug_build_carries_the_development_key_as_well() {
    let ids: Vec<KeyId> = Keys::DEBUG.keys().iter().map(|key| key.id).collect();
    assert_eq!(ids, [KeyId(1), KeyId(0xFFFF_0001)]);
}

#[test]
fn this_build_carries_the_table_of_its_kind() {
    #[cfg(debug_assertions)]
    assert_eq!(Keys::BUILT, Keys::DEBUG);
    #[cfg(not(debug_assertions))]
    assert_eq!(Keys::BUILT, Keys::RELEASE);
}

#[test]
fn every_key_of_a_release_is_a_point_that_reads() {
    for key in Keys::RELEASE.keys() {
        let point = VerifyingKey::from_bytes(&key.public).expect("a key that reads");
        assert!(!point.is_weak());
    }
}

#[cfg(debug_assertions)]
#[test]
fn the_development_key_is_the_one_its_seed_makes() {
    assert_eq!(
        sign::development().verifying_key().to_bytes(),
        DEVELOPMENT.public
    );
}

#[cfg(debug_assertions)]
#[test]
fn every_key_is_a_point_that_reads() {
    for key in Keys::DEBUG.keys() {
        let point = VerifyingKey::from_bytes(&key.public).expect("a key that reads");
        assert!(!point.is_weak());
    }
}
