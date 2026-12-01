use tempfile::TempDir;
use virtax_cluster::Configuration;

use crate::render::render_all;
use crate::spec::ClusterSpec;
use crate::state::ClusterState;
use crate::write_starter_config;

const EXAMPLE: &str = include_str!("../cluster.example.toml");

#[test]
fn example_cluster_spec_validates_and_renders_valid_virtax_configs() {
    let spec = ClusterSpec::parse(EXAMPLE).expect("example cluster.toml should be valid");
    let temp = TempDir::new().expect("temp dir");
    let state = ClusterState::load_or_init(temp.path(), spec.cluster.issuers.is_empty())
        .expect("init state");

    let rendered = render_all(&spec, &state).expect("render cluster");
    assert_eq!(rendered.controls.len(), 1);
    assert_eq!(rendered.workers.len(), 1);
    assert_eq!(rendered.ingress.len(), 1);

    let control_cfg: Configuration =
        toml::from_str(&rendered.controls[0].control_toml).expect("valid control.toml");
    assert_eq!(control_cfg.own.name.as_str(), "ctl-0");
    assert_eq!(control_cfg.common.controls.len(), 1);
    assert_eq!(control_cfg.common.issuers.len(), 1);
    assert_eq!(
        control_cfg
            .common
            .default_issuer
            .as_ref()
            .map(|i| i.as_str()),
        Some("default")
    );
    assert!(
        rendered.controls[0]
            .console_env
            .contains("VIRTAX_CONSOLE_LISTEN=10.20.63.10:7480")
    );
    assert!(
        rendered.controls[0]
            .console_env
            .contains("VIRTAX_CONSOLE_CONTROL=10.20.63.10")
    );

    let worker_cfg: Configuration =
        toml::from_str(&rendered.workers[0].worker_toml).expect("valid worker.toml");
    assert_eq!(worker_cfg.own.name.as_str(), "worker-0");
    assert_eq!(worker_cfg.own.spare, Some(2));
    assert!(
        rendered.workers[0]
            .storage_toml
            .contains("ce523a37-6d45-4c82-8c87-26be7a23ffe0")
    );
    assert!(rendered.workers[0].worker_env.contains("--outside eth0"));
    assert!(
        rendered.workers[0]
            .worker_env
            .contains("--stretch storage-1:0:549755813888")
    );

    let ingress_cfg: Configuration =
        toml::from_str(&rendered.ingress[0].ingress_toml).expect("valid ingress.toml");
    assert_eq!(ingress_cfg.own.name.as_str(), "ingress-0");
    assert_eq!(ingress_cfg.own.addresses.len(), 2);
    assert!(ingress_cfg.own.dns.is_some());
}

#[test]
fn state_reuses_existing_secrets_across_runs() {
    let temp = TempDir::new().expect("temp dir");
    let mut first = ClusterState::load_or_init(temp.path(), true).expect("first init");
    first.save_api_key("vx_test_secret_key").expect("save key");

    let second = ClusterState::load_or_init(temp.path(), true).expect("second load");
    assert_eq!(first.kek, second.kek);
    assert_eq!(first.node_key, second.node_key);
    assert_eq!(first.ca_cert_pem, second.ca_cert_pem);
    assert_eq!(first.ca_key_pem, second.ca_key_pem);
    assert_eq!(second.api_key.as_deref(), Some("vx_test_secret_key"));
}

#[test]
fn rejects_invalid_control_count() {
    let two_controls = r#"
[release]
url = "https://storage.googleapis.com/example"

[[control]]
name = "ctl-0"
ssh = "ubuntu@10.0.0.1"
at = "10.0.0.1"

[[control]]
name = "ctl-1"
ssh = "ubuntu@10.0.0.2"
at = "10.0.0.2"
"#;
    let error = ClusterSpec::parse(two_controls).expect_err("2 controls should fail");
    assert!(error.to_string().contains("1 or 3"));
}

#[test]
fn rejects_stretch_referencing_unknown_pool() {
    let bad_stretch = r#"
[release]
url = "https://storage.googleapis.com/example"

[[control]]
name = "ctl-0"
ssh = "ubuntu@10.0.0.1"
at = "10.0.0.1"

[[worker]]
name = "worker-0"
ssh = "ubuntu@10.0.0.2"
at = "10.0.0.2"
outside = "eth0"
stretches = ["missing-pool:0..1MiB"]

[worker.storage.target]
paths = ["10.0.0.10:4420"]
subsystem = "nqn.2024-08.example:block"
host_nqn = "nqn.2014-08.example:worker-0"
host_id = "9927973b-576a-4b2a-a9dc-46476fbd21e1"

[worker.storage.pools.storage-1]
nguid = "ce523a37-6d45-4c82-8c87-26be7a23ffe0"
"#;
    let error = ClusterSpec::parse(bad_stretch).expect_err("unknown pool should fail");
    assert!(error.to_string().contains("unknown pool"));
}

#[test]
fn release_section_defaults_to_virtax_releases_bucket() {
    let minimal = r#"
[[control]]
name = "ctl-0"
ssh = "ubuntu@10.0.0.1"
at = "10.0.0.1"
"#;
    let spec = ClusterSpec::parse(minimal).expect("minimal cluster spec should be valid");
    assert_eq!(
        spec.release.url,
        "https://storage.googleapis.com/virtax-releases"
    );
    assert_eq!(spec.release.version, "latest");
}

#[test]
fn supports_human_readable_stretches_and_disjoint_multi_worker_slices() {
    let two_workers = r#"
[[control]]
name = "ctl-0"
ssh = "ubuntu@10.0.0.1"
at = "10.0.0.1"

[[worker]]
name = "worker-0"
ssh = "ubuntu@10.0.0.2"
at = "10.0.0.2"
outside = "eth0"
stretches = ["storage-1:0..512GiB"]

[worker.storage.target]
paths = ["10.0.0.10:4420"]
subsystem = "nqn.2024-08.example:block"
host_nqn = "nqn.2014-08.example:worker-0"
host_id = "9927973b-576a-4b2a-a9dc-46476fbd21e1"

[worker.storage.pools.storage-1]
nguid = "ce523a37-6d45-4c82-8c87-26be7a23ffe0"

[[worker]]
name = "worker-1"
ssh = "ubuntu@10.0.0.3"
at = "10.0.0.3"
outside = "eth0"
stretches = ["storage-1:512GiB..1TiB"]

[worker.storage.target]
paths = ["10.0.0.10:4420"]
subsystem = "nqn.2024-08.example:block"
host_nqn = "nqn.2014-08.example:worker-1"
host_id = "419f308a-1a1b-424a-87bd-fec269a259ca"

[worker.storage.pools.storage-1]
nguid = "ce523a37-6d45-4c82-8c87-26be7a23ffe0"
"#;
    let spec = ClusterSpec::parse(two_workers).expect("disjoint slices should be valid");
    let temp = TempDir::new().expect("temp dir");
    let state = ClusterState::load_or_init(temp.path(), true).expect("init state");
    let rendered = render_all(&spec, &state).expect("render");
    assert!(
        rendered.workers[0]
            .worker_env
            .contains("--stretch storage-1:0:549755813888")
    );
    assert!(
        rendered.workers[1]
            .worker_env
            .contains("--stretch storage-1:549755813888:1099511627776")
    );
}

#[test]
fn rejects_overlapping_stretches_on_same_nvme_namespace() {
    let overlapping = r#"
[[control]]
name = "ctl-0"
ssh = "ubuntu@10.0.0.1"
at = "10.0.0.1"

[[worker]]
name = "worker-0"
ssh = "ubuntu@10.0.0.2"
at = "10.0.0.2"
outside = "eth0"
stretches = ["pool-a:0..512GiB"]

[worker.storage.target]
paths = ["10.0.0.10:4420"]
subsystem = "nqn.2024-08.example:block"
host_nqn = "nqn.2014-08.example:worker-0"
host_id = "9927973b-576a-4b2a-a9dc-46476fbd21e1"

[worker.storage.pools.pool-a]
nguid = "ce523a37-6d45-4c82-8c87-26be7a23ffe0"

[[worker]]
name = "worker-1"
ssh = "ubuntu@10.0.0.3"
at = "10.0.0.3"
outside = "eth0"
stretches = ["pool-b:256GiB..768GiB"]

[worker.storage.target]
paths = ["10.0.0.10:4420"]
subsystem = "nqn.2024-08.example:block"
host_nqn = "nqn.2014-08.example:worker-1"
host_id = "419f308a-1a1b-424a-87bd-fec269a259ca"

[worker.storage.pools.pool-b]
nguid = "CE523A376D454C828C8726BE7A23FFE0"
"#;
    let error = ClusterSpec::parse(overlapping).expect_err("overlapping stretches should fail");
    assert!(error.to_string().contains("overlapping worker stretches"));
}

#[test]
fn init_writes_valid_template_and_guards_existing_file() {
    let temp = TempDir::new().expect("temp dir");
    let path = temp.path().join("cluster.toml");

    write_starter_config(&path, false).expect("first init should succeed");
    ClusterSpec::load(&path).expect("generated starter config should validate");

    let error = write_starter_config(&path, false).expect_err("second init without force fails");
    assert!(error.to_string().contains("already exists"));

    write_starter_config(&path, true).expect("init with --force should overwrite");
}

#[test]
fn renders_cluster_telemetry_into_node_and_storage_configs_and_redacts_debug() {
    let input = r#"
[cluster.telemetry]
endpoint = "https://otel.example.com:4317"
protocol = "http"
headers = { Authorization = "Bearer super-secret-token" }
traces = true
metrics = true
logs = false
sample = 0.25
metrics_every = 15
resource = { "deployment.environment.name" = "staging" }

[[control]]
name = "ctl-0"
ssh = "ubuntu@10.0.0.1"
at = "10.0.0.1"

[[worker]]
name = "worker-0"
ssh = "ubuntu@10.0.0.2"
at = "10.0.0.2"
outside = "eth0"
stretches = ["storage-1:0..512GiB"]

[worker.storage.target]
paths = ["10.0.0.10:4420"]
subsystem = "nqn.2024-08.example:block"
host_nqn = "nqn.2014-08.example:worker-0"
host_id = "9927973b-576a-4b2a-a9dc-46476fbd21e1"

[worker.storage.pools.storage-1]
nguid = "ce523a37-6d45-4c82-8c87-26be7a23ffe0"

[[ingress]]
name = "ingress-0"
ssh = "ubuntu@10.0.0.3"
at = "10.0.0.3"
addresses = ["203.0.113.10"]
"#;
    let spec = ClusterSpec::parse(input).expect("valid telemetry spec");
    let debug = format!("{:?}", spec.cluster.telemetry);
    assert!(
        !debug.contains("super-secret-token"),
        "telemetry Debug output leaked secret header: {debug}"
    );
    let temp = TempDir::new().expect("temp dir");
    let state = ClusterState::load_or_init(temp.path(), true).expect("init state");
    let rendered = render_all(&spec, &state).expect("render with telemetry");

    assert!(
        rendered.controls[0]
            .control_toml
            .contains("[common.telemetry]")
    );
    assert!(
        rendered.controls[0]
            .control_toml
            .contains("https://otel.example.com:4317")
    );
    assert!(
        rendered.workers[0]
            .worker_toml
            .contains("[common.telemetry]")
    );
    assert!(
        rendered.ingress[0]
            .ingress_toml
            .contains("[common.telemetry]")
    );
    assert!(rendered.workers[0].storage_toml.contains("[telemetry]"));
    assert!(
        rendered.workers[0]
            .storage_toml
            .contains("https://otel.example.com:4317")
    );
    assert!(
        rendered.workers[0]
            .storage_toml
            .contains("metrics_every = 15")
    );
}

#[test]
fn rejects_invalid_cluster_telemetry() {
    let bad = r#"
[cluster.telemetry]
endpoint = "ftp://otel.example.com"

[[control]]
name = "ctl-0"
ssh = "ubuntu@10.0.0.1"
at = "10.0.0.1"
"#;
    let err = ClusterSpec::parse(bad).expect_err("ftp endpoint must be rejected");
    assert!(err.to_string().contains("http or https"));

    let bad_sample = r#"
[cluster.telemetry]
endpoint = "https://otel.example.com:4317"
sample = 1.5

[[control]]
name = "ctl-0"
ssh = "ubuntu@10.0.0.1"
at = "10.0.0.1"
"#;
    let err = ClusterSpec::parse(bad_sample).expect_err("sample > 1 must be rejected");
    assert!(err.to_string().contains("between 0 and 1"));
}
