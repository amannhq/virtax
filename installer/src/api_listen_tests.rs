use tempfile::TempDir;
use virtax_cluster::Configuration;

use crate::render::render_all;
use crate::spec::ClusterSpec;
use crate::state::ClusterState;
use crate::up::{OWN_API_LISTEN, ReleaseManifest, strict_keys, unknown_to};

const EXAMPLE: &str = include_str!("../cluster.example.toml");

fn with_api_listen() -> String {
    EXAMPLE.replacen(
        "# api_listen = \"198.51.100.10:7400\"",
        "api_listen = \"198.51.100.10:7400\"",
        1,
    )
}

#[test]
fn a_control_node_s_api_listen_reaches_its_own_configuration_and_the_control_program_reads_it() {
    let with = with_api_listen();
    assert_ne!(with, EXAMPLE, "the starter shows api_listen, commented");
    let spec = ClusterSpec::parse(&with).expect("a control node may say api_listen");
    assert_eq!(
        spec.control[0]
            .api_listen_addr()
            .expect("an address")
            .to_string(),
        "198.51.100.10:7400"
    );
    let temp = TempDir::new().expect("a directory");
    let state = ClusterState::load_or_init(temp.path(), true).expect("a state");
    let rendered = render_all(&spec, &state).expect("rendered");
    let control: Configuration =
        toml::from_str(&rendered.controls[0].control_toml).expect("control reads it");
    assert_eq!(
        control.own.api_listen.map(|at| at.to_string()).as_deref(),
        Some("198.51.100.10:7400")
    );
    assert_eq!(
        control.own.listen.to_string(),
        "192.0.2.10",
        "the nodes' address is as it was"
    );
}

#[test]
fn without_api_listen_the_api_is_where_it_always_was_and_nothing_new_is_written() {
    let spec = ClusterSpec::parse(EXAMPLE).expect("the starter");
    assert_eq!(
        spec.control[0]
            .api_listen_addr()
            .expect("an address")
            .to_string(),
        "192.0.2.10:7400"
    );
    let temp = TempDir::new().expect("a directory");
    let state = ClusterState::load_or_init(temp.path(), true).expect("a state");
    let rendered = render_all(&spec, &state).expect("rendered");
    assert!(!rendered.controls[0].control_toml.contains("api_listen"));
    assert!(
        strict_keys(&spec)
            .iter()
            .all(|key| key.knows != OWN_API_LISTEN)
    );
}

#[test]
fn a_release_that_does_not_say_it_knows_api_listen_is_refused_while_a_control_node_sets_it() {
    let spec = ClusterSpec::parse(&with_api_listen()).expect("valid");
    let keys = strict_keys(&spec);
    assert_eq!(
        keys.iter().map(|key| key.knows).collect::<Vec<_>>(),
        [OWN_API_LISTEN]
    );
    let older: ReleaseManifest = serde_json::from_str(
        r#"{"version":"0.1.12","kernel_releases":["k"],"guest_library":"g","knows":["common.usage_reports"]}"#,
    )
    .expect("a manifest of a release before");
    assert!(!older.knows(OWN_API_LISTEN));
    assert_eq!(
        unknown_to(&keys[0], "0.1.12"),
        "a control node sets api_listen, and release 0.1.12 does not say it knows the key: a node reads its configuration strictly and does not start with a key it does not know; install a release that knows it, or leave api_listen out"
    );
}
