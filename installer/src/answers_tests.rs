use std::process::Command;

use crate::spec::ClusterSpec;
use crate::up::{
    ANSWERS, RAISE_AFTER, ReleaseManifest, answers_check, answers_unknown_to, sets_answers,
    strict_keys, unknown_to,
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
        .arg(format!("{cat}\n{}", answers_check("worker", "r2")))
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
        answers_unknown_to("r1"),
        "cluster.ranges sets answers, and release r1 does not say it knows the key: a node reads its configuration strictly and does not start with a key it does not know; install a release that knows it, or leave answers out"
    );
}

#[test]
fn only_a_cluster_file_with_a_range_that_says_answers_sets_them() {
    let plain = ClusterSpec::parse(EXAMPLE).expect("the example is valid");
    assert!(!sets_answers(&plain));
    let with = EXAMPLE.replacen(
        "name = \"ports\"\nuse = \"ports\"\n",
        "name = \"ports\"\nuse = \"ports\"\nanswers = \"from-worker\"\n",
        1,
    );
    assert_ne!(with, EXAMPLE, "the example has a ports range");
    let spec = ClusterSpec::parse(&with).expect("a range may say answers");
    assert!(sets_answers(&spec));
}

/// The release build writes the key into every manifest it makes.
#[test]
fn the_release_build_says_its_nodes_know_answers() {
    let build = include_str!("../../release/build");
    assert!(build.contains(r#""knows": ["ranges.answers", "common.raise_after"]"#));
}

#[test]
fn a_release_that_does_not_say_it_knows_raise_after_is_refused_while_the_cluster_file_sets_it() {
    let plain = ClusterSpec::parse(EXAMPLE).expect("the example is valid");
    assert!(
        strict_keys(&plain).is_empty(),
        "the example sets no key older nodes refuse"
    );
    let with = EXAMPLE.replacen("# raise_after = 3600", "raise_after = 600\n#", 1);
    let spec = ClusterSpec::parse(&with).expect("the cluster file may say raise_after");
    let keys = strict_keys(&spec);
    assert_eq!(
        keys.iter().map(|key| key.knows).collect::<Vec<_>>(),
        [RAISE_AFTER]
    );
    let older: ReleaseManifest = serde_json::from_str(
        r#"{"version":"r1","kernel_releases":["k"],"guest_library":"g","knows":["ranges.answers"]}"#,
    )
    .expect("a manifest that knows only answers");
    assert!(!older.knows(RAISE_AFTER));
    assert_eq!(
        unknown_to(&keys[0], "r1"),
        "cluster sets raise_after, and release r1 does not say it knows the key: a node reads its configuration strictly and does not start with a key it does not know; install a release that knows it, or leave raise_after out"
    );
}
