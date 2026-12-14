use serde_json::json;
use virtax_license::{At, Keys, Licensed, Rejection};

use super::seen;

fn shaped(cluster: Option<&virtax_license::ClusterId>, licensed: &Licensed) -> serde_json::Value {
    virtax_client::shape::answer(
        &seen(cluster, licensed),
        "virtax.control.license.LicenseSeen",
    )
}

#[test]
fn no_license_and_no_id_is_the_state_alone() {
    assert_eq!(shaped(None, &Licensed::None), json!({"state": "none"}));
}

#[test]
fn a_license_not_taken_says_why_and_nothing_of_its_text() {
    let cluster = "00112233445566778899aabbccddeeff".parse().expect("an id");
    assert_eq!(
        shaped(Some(&cluster), &Licensed::Rejected(Rejection::BadSignature)),
        json!({"cluster": "00112233445566778899aabbccddeeff", "state": "rejected", "why": "bad-signature"})
    );
}

#[test]
fn a_license_that_stands_says_everything_it_names() {
    let licensed = Keys::DEBUG.licensed(
        Some(include_str!("../../license/tests/vectors/expired.txt")),
        None,
        At(1_797_206_400),
    );
    assert_eq!(
        shaped(None, &licensed),
        json!({
            "state": "expired",
            "license": {
                "id": "0f0e0d0c0b0a09080706050403020100",
                "licensee": "Example-Ltd",
                "issued": "2026-01-01T00:00:00Z",
                "expires": "2026-01-30T23:59:59Z",
                "grace": 0,
                "terms": "evaluation",
                "features": [],
            },
        })
    );
    let opt_out = Keys::DEBUG.licensed(
        Some(include_str!("../../license/tests/vectors/opt-out.txt")),
        None,
        At(1_797_206_400),
    );
    assert_eq!(
        shaped(None, &opt_out)["license"]["features"],
        json!(["usage-reports-opt-out"])
    );
    assert_eq!(shaped(None, &opt_out)["license"]["terms"], "commercial");
    let no_terms = Keys::DEBUG.licensed(
        Some(include_str!("../../license/tests/vectors/no-terms.txt")),
        None,
        At(1_797_206_400),
    );
    assert!(shaped(None, &no_terms)["license"].get("terms").is_none());
}

#[test]
fn no_license_is_proposed_below_the_sixth_rules() {
    let at = |rules| {
        virtax_cluster::state::State::from(virtax_cluster::proto::State {
            rules,
            ..Default::default()
        })
    };
    assert!(!super::proposes(&at(5)));
    assert!(super::proposes(&at(6)));
}
