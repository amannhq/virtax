#![cfg(debug_assertions)]

mod sign;

use sign::{payload, text};
use virtax_license::{At, ClusterId, Keys, Licensed, Rejection};

const DAY: i64 = 86_400;
const EXPIRES: i64 = 4_102_531_199;

fn state(grace_days: u32, now: i64) -> &'static str {
    let mut license = payload();
    license.grace_days = grace_days;
    Keys::DEBUG
        .licensed(Some(&text(&license)), None, At(now))
        .name()
}

#[test]
fn valid_until_30_days_before_it_expires() {
    assert_eq!(state(30, 1_797_206_400), "valid");
    assert_eq!(state(30, EXPIRES - 30 * DAY - 1), "valid");
    assert_eq!(state(30, EXPIRES - 30 * DAY), "expiring-soon");
}

#[test]
fn expiring_soon_up_to_the_second_it_expires() {
    assert_eq!(state(30, EXPIRES - 1), "expiring-soon");
    assert_eq!(state(30, EXPIRES), "expiring-soon");
    assert_eq!(state(30, EXPIRES + 1), "grace");
}

#[test]
fn in_grace_for_its_days_then_expired() {
    assert_eq!(state(30, EXPIRES + 30 * DAY), "grace");
    assert_eq!(state(30, EXPIRES + 30 * DAY + 1), "expired");
    assert_eq!(state(7, EXPIRES + 7 * DAY), "grace");
    assert_eq!(state(7, EXPIRES + 7 * DAY + 1), "expired");
    assert_eq!(state(45, EXPIRES + 30 * DAY + 1), "expired");
}

#[test]
fn with_no_grace_expired_the_second_after_it_expires() {
    assert_eq!(state(0, EXPIRES), "expiring-soon");
    assert_eq!(state(0, EXPIRES + 1), "expired");
}

#[test]
fn a_license_issued_for_30_days_or_fewer_expires_soon_from_its_first_day() {
    let mut short = payload();
    short.expires = short.issued + 30 * DAY;
    let seen = Keys::DEBUG.licensed(Some(&text(&short)), None, At(short.issued));
    assert_eq!(seen.name(), "expiring-soon");
}

#[test]
fn none_without_a_text_and_rejected_with_its_reason() {
    assert_eq!(Keys::DEBUG.licensed(None, None, At(0)), Licensed::None);
    assert_eq!(
        Keys::RELEASE.licensed(Some(&text(&payload())), None, At(0)),
        Licensed::Rejected(Rejection::UnknownKey)
    );
    let mut bound = payload();
    bound.cluster = Some(String::from("00112233445566778899aabbccddeeff"));
    let other: ClusterId = "ffeeddccbbaa99887766554433221100".parse().expect("an id");
    assert_eq!(
        Keys::DEBUG.licensed(Some(&text(&bound)), Some(&other), At(0)),
        Licensed::Rejected(Rejection::OtherCluster)
    );
}

#[test]
fn which_states_stand() {
    let standing: Vec<bool> = [1_797_206_400, EXPIRES, EXPIRES + 1, EXPIRES + 31 * DAY]
        .map(|now| {
            Keys::DEBUG
                .licensed(Some(&text(&payload())), None, At(now))
                .stands()
        })
        .to_vec();
    assert_eq!(standing, [true, true, true, false]);
    assert!(!Licensed::None.stands());
    assert!(!Licensed::Rejected(Rejection::BadDates).stands());
}
