use std::process::Command;

use crate::spec::ClusterSpec;
use crate::up::{
    ANSWERS, LARGEST_SEGMENT, ReleaseManifest, keys_check, keys_unknown_to, new_range_keys,
};

const EXAMPLE: &str = include_str!("../cluster.example.toml");

/// What a node's answers check says when the release stamp of its role
/// reads `installed`, or is missing when none. The stamp is read through a
/// stand-in `cat`, so nothing on this host is read.
fn checked(installed: Option<&str>) -> (bool, String) {
    let cat = match installed {
        Some(release) => format!("cat() {{ echo {release}; }}"),
        None => "cat() { return 1; }".to_owned(),
    };
    let output = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "{cat}\n{}",
            keys_check("worker", "r2", &["answers"])
        ))
        .output()
        .expect("sh runs");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    )
}

#[test]
fn a_node_of_an_older_release_is_refused_while_the_cluster_file_sets_answers() {
    let (passed, said) = checked(Some("r1"));
    assert!(!passed);
    assert_eq!(
        said,
        "this node runs release r1, and cluster.ranges sets answers, which a node of an older release refuses: it reads its configuration strictly and does not start with a key it does not know. Install release r2 on every node without answers first, then set answers"
    );
}

#[test]
fn a_node_of_the_release_itself_or_with_none_installed_passes() {
    assert_eq!(checked(Some("r2")), (true, String::new()));
    assert_eq!(checked(None), (true, String::new()));
}

#[test]
fn a_release_that_does_not_say_it_knows_answers_is_refused_in_its_words() {
    let older: ReleaseManifest =
        serde_json::from_str(r#"{"version":"r1","kernel_releases":["k"],"guest_library":"g"}"#)
            .expect("a manifest from before knows");
    assert!(!older.knows(ANSWERS));
    let knowing: ReleaseManifest = serde_json::from_str(
        r#"{"version":"r2","kernel_releases":["k"],"guest_library":"g","knows":["ranges.answers"]}"#,
    )
    .expect("a manifest that knows answers");
    assert!(knowing.knows(ANSWERS));
    assert_eq!(
        keys_unknown_to("r1", &["answers"]),
        "cluster.ranges sets answers, and release r1 does not say it knows the key: a node reads its configuration strictly and does not start with a key it does not know; install a release that knows it, or leave answers out"
    );
}

#[test]
fn only_a_cluster_file_with_a_range_that_says_answers_sets_them() {
    let plain = ClusterSpec::parse(EXAMPLE).expect("the example is valid");
    assert!(new_range_keys(&plain).is_empty());
    let with = EXAMPLE.replacen(
        "name = \"ports\"\nuse = \"ports\"\n",
        "name = \"ports\"\nuse = \"ports\"\nanswers = \"from-worker\"\n",
        1,
    );
    assert_ne!(with, EXAMPLE, "the example has a ports range");
    let spec = ClusterSpec::parse(&with).expect("a range may say answers");
    assert_eq!(new_range_keys(&spec), [("answers", ANSWERS)]);
}

/// The release build writes the key into every manifest it makes.
#[test]
fn the_release_build_says_its_nodes_know_answers() {
    let build = include_str!("../../release/build");
    assert!(build.contains(r#""knows": ["ranges.answers", "ranges.largest_segment"]"#));
}

#[test]
fn a_cluster_file_that_caps_segments_needs_a_release_that_knows_the_key() {
    let with = EXAMPLE.replacen(
        "name = \"ports\"\nuse = \"ports\"\n",
        "name = \"ports\"\nuse = \"ports\"\nlargest_segment = 1300\nanswers = \"from-worker\"\n",
        1,
    );
    let spec = ClusterSpec::parse(&with).expect("a range may cap its segments");
    assert_eq!(
        new_range_keys(&spec),
        [("answers", ANSWERS), ("largest_segment", LARGEST_SEGMENT)]
    );
    let knows_answers: ReleaseManifest = serde_json::from_str(
        r#"{"version":"r2","kernel_releases":["k"],"guest_library":"g","knows":["ranges.answers"]}"#,
    )
    .expect("a manifest that knows answers only");
    assert!(!knows_answers.knows(LARGEST_SEGMENT));
    assert_eq!(
        keys_unknown_to("r2", &["largest_segment"]),
        "cluster.ranges sets largest_segment, and release r2 does not say it knows the key: a node reads its configuration strictly and does not start with a key it does not know; install a release that knows it, or leave largest_segment out"
    );
    let output = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "cat() {{ echo r1; }}\n{}",
            keys_check("ingress", "r3", &["answers", "largest_segment"])
        ))
        .output()
        .expect("sh runs");
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim(),
        "this node runs release r1, and cluster.ranges sets answers and largest_segment, which a node of an older release refuses: it reads its configuration strictly and does not start with a key it does not know. Install release r3 on every node without answers and largest_segment first, then set answers and largest_segment"
    );
}
