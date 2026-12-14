use virtax_license::{At, ClusterId, Feature, Keys, Licensed, Rejection};

const OPT_OUT: &str = include_str!("vectors/opt-out.txt");
const NO_FEATURES: &str = include_str!("vectors/no-features.txt");
const UNKNOWN_FEATURE: &str = include_str!("vectors/unknown-feature.txt");
const BOUND_CLUSTER: &str = include_str!("vectors/bound-cluster.txt");
const EXPIRED: &str = include_str!("vectors/expired.txt");
const ALL: [&str; 5] = [
    OPT_OUT,
    NO_FEATURES,
    UNKNOWN_FEATURE,
    BOUND_CLUSTER,
    EXPIRED,
];

const ISSUED: At = At(1_797_206_400);
const EXPIRES: At = At(4_102_531_199);

fn bound() -> ClusterId {
    "00112233445566778899aabbccddeeff"
        .parse()
        .expect("a cluster id")
}

fn other() -> ClusterId {
    "ffeeddccbbaa99887766554433221100"
        .parse()
        .expect("a cluster id")
}

#[test]
fn opt_out_reads_for_any_cluster_with_its_feature() {
    for cluster in [None, Some(bound()), Some(other())] {
        let license = Keys::DEBUG.read(OPT_OUT, cluster.as_ref()).expect("taken");
        assert_eq!(license.id.to_string(), "000102030405060708090a0b0c0d0e0f");
        assert_eq!(license.licensee, "Example-Ltd");
        assert_eq!((license.issued, license.expires), (ISSUED, EXPIRES));
        assert_eq!(license.grace_days, 30);
        assert_eq!(license.cluster, None);
        assert_eq!(license.features, [Feature::UsageReportsOptOut]);
    }
}

#[test]
fn no_features_reads_with_none_and_no_grace() {
    let license = Keys::DEBUG.read(NO_FEATURES, None).expect("taken");
    assert_eq!(license.id.to_string(), "000102030405060708090a0b0c0d0e0f");
    assert_eq!((license.issued, license.expires), (ISSUED, EXPIRES));
    assert_eq!(license.grace_days, 0);
    assert!(license.features.is_empty());
}

#[test]
fn an_unknown_feature_is_passed_over() {
    let license = Keys::DEBUG.read(UNKNOWN_FEATURE, None).expect("taken");
    assert_eq!(license.grace_days, 30);
    assert!(license.features.is_empty());
}

#[test]
fn a_bound_license_is_taken_only_in_its_cluster() {
    let license = Keys::DEBUG
        .read(BOUND_CLUSTER, Some(&bound()))
        .expect("taken");
    assert_eq!(license.cluster, Some(bound()));
    assert_eq!(license.features, [Feature::UsageReportsOptOut]);
    assert_eq!(
        Keys::DEBUG.read(BOUND_CLUSTER, Some(&other())),
        Err(Rejection::OtherCluster)
    );
    assert_eq!(
        Keys::DEBUG.read(BOUND_CLUSTER, None),
        Err(Rejection::OtherCluster)
    );
}

#[test]
fn an_expired_license_reads_and_stands_expired() {
    let license = Keys::DEBUG
        .read(EXPIRED, None)
        .expect("a text that holds is a license");
    assert_eq!(license.id.to_string(), "0f0e0d0c0b0a09080706050403020100");
    assert_eq!(
        (license.issued, license.expires),
        (At(1_767_225_600), At(1_782_863_999))
    );
    assert_eq!(license.grace_days, 7);
    assert!(license.features.is_empty());
    let now = At(1_797_206_400);
    assert_eq!(
        Keys::DEBUG.licensed(Some(EXPIRED), None, now),
        Licensed::Expired(license)
    );
}

#[test]
fn a_release_build_takes_none_of_them() {
    for text in ALL {
        assert_eq!(
            Keys::RELEASE.read(text, Some(&bound())),
            Err(Rejection::UnknownKey)
        );
    }
}

#[test]
fn this_build_reads_them_as_its_kind_of_build_does() {
    for text in ALL {
        let expected = if cfg!(debug_assertions) {
            Keys::DEBUG.read(text, Some(&bound()))
        } else {
            Err(Rejection::UnknownKey)
        };
        assert_eq!(virtax_license::read(text, Some(&bound())), expected);
    }
}

#[test]
fn feature_1_is_named_usage_reports_opt_out() {
    assert_eq!(Feature::UsageReportsOptOut.number(), 1);
    assert_eq!(Feature::UsageReportsOptOut.name(), "usage-reports-opt-out");
}
