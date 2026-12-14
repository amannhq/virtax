use virtax_license::{ClusterId, Feature, Keys, Rejection};

const ALL: [&str; 5] = [
    include_str!("vectors/opt-out.txt"),
    include_str!("vectors/no-features.txt"),
    include_str!("vectors/unknown-feature.txt"),
    include_str!("vectors/bound-cluster.txt"),
    include_str!("vectors/expired.txt"),
];

fn bound() -> ClusterId {
    "00112233445566778899aabbccddeeff"
        .parse()
        .expect("a cluster id")
}

#[test]
fn a_release_build_takes_none_of_the_vectors() {
    for text in ALL {
        assert_eq!(
            Keys::RELEASE.read(text, Some(&bound())),
            Err(Rejection::UnknownKey)
        );
    }
}

#[test]
fn this_build_reads_the_vectors_as_its_kind_of_build_does() {
    for text in ALL {
        #[cfg(debug_assertions)]
        let expected = Keys::DEBUG.read(text, Some(&bound()));
        #[cfg(not(debug_assertions))]
        let expected = Err(Rejection::UnknownKey);
        assert_eq!(virtax_license::read(text, Some(&bound())), expected);
    }
}

#[test]
fn feature_1_is_named_usage_reports_opt_out() {
    assert_eq!(Feature::UsageReportsOptOut.number(), 1);
    assert_eq!(Feature::UsageReportsOptOut.name(), "usage-reports-opt-out");
}
