use std::process::Command;

use tempfile::TempDir;
use virtax_cluster::proto::{
    Health, Ingress, Learner, Member, Membership, Placement, Worker, learner,
};

use crate::control_api::{DrainFor, check_can_drain_worker};
use crate::render::render_all;
use crate::spec::ClusterSpec;
use crate::state::ClusterState;
use crate::up::{
    ReconcilePlan, control_probe_script, ingress_probe_script, parse_probe_output, plan_reconcile,
    sha256_hex, worker_probe_script,
};

const INSTALL_NODE: &str = include_str!("../node/install-node.sh");
const WORKER_UNIT: &str = include_str!("../node/systemd/virtax-worker.service");

fn worker_member(
    name: &str,
    membership: Membership,
    placement: Placement,
    health: Health,
) -> Member {
    Member {
        node: Some(Learner {
            kind: Some(learner::Kind::Worker(Worker {
                name: name.to_owned(),
                at: "10.0.0.1".to_owned(),
            })),
        }),
        membership: membership as i32,
        placement: Some(placement as i32),
        health: health as i32,
        ..Default::default()
    }
}

fn ingress_member(name: &str) -> Member {
    Member {
        node: Some(Learner {
            kind: Some(learner::Kind::Ingress(Ingress {
                name: name.to_owned(),
                at: "10.0.0.20".to_owned(),
            })),
        }),
        membership: Membership::Serving as i32,
        placement: None,
        health: Health::Alive as i32,
        ..Default::default()
    }
}

fn sample_spec() -> ClusterSpec {
    let toml = r#"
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
host_id = "00000000-0000-4000-8000-000000000001"

[worker.storage.pools.storage-1]
nguid = "00000000-0000-4000-8000-0000000000aa"

[[worker]]
name = "worker-2"
ssh = "ubuntu@10.0.0.4"
at = "10.0.0.4"
outside = "eth0"
stretches = ["storage-1:512GiB..1TiB"]

[worker.storage.target]
paths = ["10.0.0.10:4420"]
subsystem = "nqn.2024-08.example:block"
host_nqn = "nqn.2014-08.example:worker-2"
host_id = "00000000-0000-4000-8000-000000000002"

[worker.storage.pools.storage-1]
nguid = "00000000-0000-4000-8000-0000000000aa"

[[ingress]]
name = "ingress-0"
ssh = "ubuntu@10.0.0.20"
at = "10.0.0.20"
addresses = ["203.0.113.10"]

[[ingress]]
name = "ingress-2"
ssh = "ubuntu@10.0.0.22"
at = "10.0.0.22"
addresses = ["203.0.113.12"]
"#;
    ClusterSpec::parse(toml).expect("valid sample spec")
}

#[test]
fn plan_reconcile_classifies_added_existing_and_removed_workers_and_ingress() {
    let spec = sample_spec();
    let members = vec![
        worker_member(
            "worker-0",
            Membership::Serving,
            Placement::Included,
            Health::Alive,
        ),
        worker_member(
            "worker-1",
            Membership::Serving,
            Placement::Included,
            Health::Alive,
        ),
        ingress_member("ingress-0"),
        ingress_member("ingress-1"),
    ];

    let plan = plan_reconcile(&spec, &members);
    assert_eq!(
        plan,
        ReconcilePlan {
            workers_to_add: vec!["worker-2".to_owned()],
            workers_existing: vec!["worker-0".to_owned()],
            workers_to_remove: vec!["worker-1".to_owned()],
            ingress_to_add: vec!["ingress-2".to_owned()],
            ingress_existing: vec!["ingress-0".to_owned()],
            ingress_to_remove: vec!["ingress-1".to_owned()],
        }
    );
}

#[test]
fn plan_reconcile_on_fresh_cluster_marks_all_nodes_to_add() {
    let spec = sample_spec();
    let plan = plan_reconcile(&spec, &[]);
    assert_eq!(plan.workers_to_add, vec!["worker-0", "worker-2"]);
    assert!(plan.workers_existing.is_empty());
    assert!(plan.workers_to_remove.is_empty());
    assert_eq!(plan.ingress_to_add, vec!["ingress-0", "ingress-2"]);
    assert!(plan.ingress_existing.is_empty());
    assert!(plan.ingress_to_remove.is_empty());
}

#[test]
fn check_can_drain_allows_empty_worker_even_when_sole_or_dead() {
    let solo = vec![worker_member(
        "worker-0",
        Membership::Serving,
        Placement::Included,
        Health::Alive,
    )];
    check_can_drain_worker("worker-0", DrainFor::Update, &solo, &[])
        .expect("empty solo worker can drain");

    let dead = vec![worker_member(
        "worker-0",
        Membership::Serving,
        Placement::Included,
        Health::Dead,
    )];
    check_can_drain_worker("worker-0", DrainFor::Update, &dead, &[])
        .expect("empty dead worker can drain");
}

#[test]
fn check_can_drain_refuses_busy_worker_without_other_available_worker() {
    let machines = vec!["mch_1".to_owned(), "mch_2".to_owned()];

    let solo = vec![worker_member(
        "worker-0",
        Membership::Serving,
        Placement::Included,
        Health::Alive,
    )];
    let err = check_can_drain_worker("worker-0", DrainFor::Update, &solo, &machines)
        .expect_err("solo busy worker cannot drain");
    let said = err.to_string();
    assert!(
        said.starts_with(
            "worker 'worker-0' cannot be updated: it has 2 machine(s) on it (mch_1, mch_2)"
        ) && said.contains("its drain could never finish")
            && said.contains("Stop or hibernate those machines first")
            && said.contains("add a worker to cluster.toml"),
        "{said}"
    );

    let err = check_can_drain_worker("worker-0", DrainFor::Removal, &solo, &machines)
        .expect_err("solo busy worker cannot be removed");
    let said = err.to_string();
    assert!(
        said.starts_with("worker 'worker-0' cannot be removed: it has 2 machine(s) on it")
            && said.contains("Stop or hibernate those machines first")
            && said.contains("keep the worker in cluster.toml"),
        "{said}"
    );

    // Other worker is excluded, draining, or dead -> still cannot receive VMs.
    for other in [
        worker_member(
            "worker-1",
            Membership::Serving,
            Placement::Excluded,
            Health::Alive,
        ),
        worker_member(
            "worker-1",
            Membership::Draining,
            Placement::Included,
            Health::Alive,
        ),
        worker_member(
            "worker-1",
            Membership::Serving,
            Placement::Included,
            Health::Dead,
        ),
    ] {
        let members = vec![
            worker_member(
                "worker-0",
                Membership::Serving,
                Placement::Included,
                Health::Alive,
            ),
            other,
        ];
        assert!(check_can_drain_worker("worker-0", DrainFor::Update, &members, &machines).is_err());
    }
}

#[test]
fn check_can_drain_refuses_dead_worker_with_machines_even_when_peer_exists() {
    let members = vec![
        worker_member(
            "worker-0",
            Membership::Serving,
            Placement::Included,
            Health::Dead,
        ),
        worker_member(
            "worker-1",
            Membership::Serving,
            Placement::Included,
            Health::Alive,
        ),
    ];
    let err = check_can_drain_worker(
        "worker-0",
        DrainFor::Update,
        &members,
        &["mch_1".to_owned()],
    )
    .expect_err("dead busy worker cannot drain");
    assert!(
        err.to_string().contains("dead worker 'worker-0'"),
        "{err:#}"
    );
}

#[test]
fn check_can_drain_allows_busy_worker_when_healthy_peer_exists() {
    let members = vec![
        worker_member(
            "worker-0",
            Membership::Serving,
            Placement::Included,
            Health::Alive,
        ),
        worker_member(
            "worker-1",
            Membership::Serving,
            Placement::Included,
            Health::Alive,
        ),
    ];
    check_can_drain_worker(
        "worker-0",
        DrainFor::Update,
        &members,
        &["mch_1".to_owned()],
    )
    .expect("busy worker can drain to healthy peer");
}

#[test]
fn probe_output_distinguishes_up_to_date_start_only_and_drain_needed() {
    let clean = parse_probe_output("");
    assert!(clean.is_up_to_date());
    assert!(!clean.needs_drain());

    let start_only = parse_probe_output("start:virtax-worker.service inactive\n");
    assert!(!start_only.is_up_to_date());
    assert!(!start_only.needs_drain());
    assert_eq!(start_only.summary(), "virtax-worker.service inactive");

    let needs_drain = parse_probe_output(
        "drain:server release 0.1.0 -> 0.2.0\ndrain:worker.toml changed\nstart:virtax-worker.service inactive\n",
    );
    assert!(!needs_drain.is_up_to_date());
    assert!(needs_drain.needs_drain());
    assert_eq!(
        needs_drain.summary(),
        "server release 0.1.0 -> 0.2.0, worker.toml changed, virtax-worker.service inactive"
    );
}

#[test]
fn probe_scripts_use_sha256_digests_without_leaking_config_contents() {
    let spec = sample_spec();
    let temp = TempDir::new().expect("temp dir");
    let state = ClusterState::load_or_init(temp.path(), true).expect("init state");
    let rendered = render_all(&spec, &state).expect("render");

    let worker_script = worker_probe_script("0.2.0", &rendered.workers[0]);
    assert!(worker_script.contains(&sha256_hex(&rendered.workers[0].worker_toml)));
    assert!(worker_script.contains(&sha256_hex(&rendered.workers[0].storage_toml)));
    assert!(worker_script.contains(&sha256_hex(&rendered.workers[0].worker_env)));
    assert!(worker_script.contains("virtax_host"));
    assert!(!worker_script.contains(&state.kek));
    assert!(!worker_script.contains(&state.node_key));

    let control_script = control_probe_script("0.2.0", &rendered.controls[0]);
    assert!(control_script.contains(&sha256_hex(&rendered.controls[0].control_toml)));
    assert!(!control_script.contains(&state.kek));

    let ingress_script = ingress_probe_script("0.2.0", &rendered.ingress[0]);
    assert!(ingress_script.contains(&sha256_hex(&rendered.ingress[0].ingress_toml)));
    assert!(!ingress_script.contains(&state.node_key));
}

/// Runs the service-convergence tail of `install-node.sh` with a stub `systemctl` to verify
/// that unchanged services are never restarted and worker/storage restarts occur cleanly.
fn run_service_convergence(
    role: &str,
    active_units: &[&str],
    restart_flags: &[&str],
    daemon_reload: bool,
) -> (bool, Vec<String>) {
    run_service_convergence_with_vmm(
        role,
        active_units,
        restart_flags,
        daemon_reload,
        false,
        false,
    )
}

fn run_service_convergence_with_vmm(
    role: &str,
    active_units: &[&str],
    restart_flags: &[&str],
    daemon_reload: bool,
    drained: bool,
    vmm_changed: bool,
) -> (bool, Vec<String>) {
    run_service_convergence_holding(
        role,
        active_units,
        restart_flags,
        daemon_reload,
        drained,
        vmm_changed,
        NOTHING_HELD,
    )
}

/// What `worker_holds` says of a worker that holds nothing of any machine.
const NOTHING_HELD: &str = "held\t\nregions\t0\ntaps\t\n";

/// install-node.sh's function `name`, as its text.
fn install_node_function(name: &str) -> &'static str {
    let start = INSTALL_NODE
        .find(&format!("{name}() {{"))
        .unwrap_or_else(|| panic!("install-node.sh has {name}"));
    let end = start
        + INSTALL_NODE[start..]
            .find("\n}\n")
            .unwrap_or_else(|| panic!("{name} ends"))
        + 3;
    &INSTALL_NODE[start..end]
}

fn run_service_convergence_holding(
    role: &str,
    active_units: &[&str],
    restart_flags: &[&str],
    daemon_reload: bool,
    drained: bool,
    vmm_changed: bool,
    holds: &str,
) -> (bool, Vec<String>) {
    let mark_start = INSTALL_NODE
        .find("mark_restart() {")
        .expect("install-node.sh has mark_restart");
    let mark_end = mark_start
        + INSTALL_NODE[mark_start..]
            .find("\n}\n")
            .expect("mark_restart ends")
        + 3;
    let tail_start = INSTALL_NODE
        .find("if [ \"$daemon_reload\" -eq 1 ]; then")
        .expect("install-node.sh has daemon_reload check");

    let dir = TempDir::new().expect("temp dir");
    let bin = dir.path().join("bin");
    let log = dir.path().join("systemctl.log");
    std::fs::create_dir_all(&bin).expect("bin dir");

    let active_case = if active_units.is_empty() {
        String::from("exit 3")
    } else {
        format!(
            "case \"$3\" in {}) exit 0 ;; *) exit 3 ;; esac",
            active_units.join("|")
        )
    };
    crate::stubs::executable(
        &bin.join("systemctl"),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"is-active\" ]; then\n    {active_case}\nfi\necho \"$*\" >> {}\nexit 0\n",
            log.display()
        ),
    );

    let mut restart_invocations = String::new();
    for flag in restart_flags {
        restart_invocations.push_str(&format!("mark_restart '{flag}'\n"));
    }

    let script = format!(
        "set -euo pipefail\nrole='{role}'\ndrained={}\nvmm_changed={}\nrestart_control=0\nrestart_console=0\nrestart_storage=0\nrestart_worker=0\nrestart_ingress=0\ndaemon_reload={}\nsay() {{ :; }}\nworker_holds() {{ printf '{}'; }}\n{}\n{}\n{}\n{}",
        usize::from(drained),
        usize::from(vmm_changed),
        usize::from(daemon_reload),
        holds,
        install_node_function("holds_nothing"),
        &INSTALL_NODE[mark_start..mark_end],
        restart_invocations,
        &INSTALL_NODE[tail_start..],
    );

    let output = Command::new("bash")
        .arg("-c")
        .arg(script)
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .output()
        .expect("bash runs");

    let calls = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    (output.status.success(), calls)
}

#[test]
fn install_node_does_not_restart_active_unchanged_worker_services() {
    let (ok, calls) = run_service_convergence(
        "worker",
        &["virtax-storage.service", "virtax-worker.service"],
        &[],
        false,
    );
    assert!(ok);
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("restart ") || c.starts_with("stop ") || c == "daemon-reload"),
        "unexpected disruptive systemctl calls: {calls:?}"
    );
}

#[test]
fn install_node_restarts_only_worker_when_storage_is_unchanged() {
    let (ok, calls) = run_service_convergence(
        "worker",
        &["virtax-storage.service", "virtax-worker.service"],
        &["virtax-worker.service"],
        false,
    );
    assert!(ok);
    assert!(calls.iter().any(|c| c == "restart virtax-worker.service"));
    assert!(
        !calls
            .iter()
            .any(|c| c == "restart virtax-storage.service" || c == "stop virtax-storage.service"),
        "storage should not be restarted: {calls:?}"
    );
}

#[test]
fn install_node_stops_worker_before_restarting_storage_without_double_restart() {
    let (ok, calls) = run_service_convergence(
        "worker",
        &["virtax-storage.service", "virtax-worker.service"],
        &["virtax-storage.service"],
        true,
    );
    assert!(ok);
    let ops: Vec<&str> = calls
        .iter()
        .filter(|c| !c.starts_with("enable "))
        .map(String::as_str)
        .collect();
    assert_eq!(
        ops,
        vec![
            "daemon-reload",
            "stop virtax-worker.service",
            "restart virtax-storage.service",
            "start virtax-worker.service",
        ]
    );
}

#[test]
fn install_node_starts_inactive_services_on_fresh_install() {
    let (ok, calls) = run_service_convergence("worker", &[], &["virtax-storage.service"], true);
    assert!(ok);
    let ops: Vec<&str> = calls
        .iter()
        .filter(|c| !c.starts_with("enable "))
        .map(String::as_str)
        .collect();
    assert_eq!(
        ops,
        vec![
            "daemon-reload",
            "start virtax-storage.service",
            "start virtax-worker.service",
        ]
    );
}

#[test]
fn install_node_does_not_restart_active_unchanged_control_or_ingress_services() {
    let (ok, calls) = run_service_convergence(
        "control",
        &["virtax-control.service", "virtax-console.service"],
        &[],
        false,
    );
    assert!(ok);
    assert!(
        !calls.iter().any(|c| c.starts_with("restart ")),
        "{calls:?}"
    );

    let (ok, calls) = run_service_convergence("ingress", &["virtax-ingress.service"], &[], false);
    assert!(ok);
    assert!(
        !calls.iter().any(|c| c.starts_with("restart ")),
        "{calls:?}"
    );
}

#[test]
fn worker_systemd_unit_preserves_running_vmms_across_worker_restarts() {
    assert!(
        WORKER_UNIT
            .lines()
            .any(|line| line.trim() == "KillMode=process"),
        "virtax-worker.service must set KillMode=process"
    );
    assert!(
        WORKER_UNIT
            .lines()
            .any(|line| line.trim() == "RuntimeDirectoryPreserve=yes"),
        "virtax-worker.service must preserve /run/virtax/vmm sockets"
    );
}

#[test]
fn install_node_refreshes_spare_vmms_only_when_drained_and_vmm_changed() {
    // Undrained worker with vmm_changed=1 must NEVER kill VMMs.
    let (ok, calls) = run_service_convergence_with_vmm(
        "worker",
        &["virtax-storage.service", "virtax-worker.service"],
        &["virtax-worker.service"],
        false,
        false,
        true,
    );
    assert!(ok);
    assert!(
        !calls.iter().any(|c| c.starts_with("kill ")),
        "undrained worker must not kill VMMs: {calls:?}"
    );

    // Drained worker with vmm_changed=1 stops worker, signals idle spare VMMs, then starts worker.
    let (ok, calls) = run_service_convergence_with_vmm(
        "worker",
        &["virtax-storage.service", "virtax-worker.service"],
        &["virtax-storage.service"],
        false,
        true,
        true,
    );
    assert!(ok);
    let ops: Vec<&str> = calls
        .iter()
        .filter(|c| !c.starts_with("enable "))
        .map(String::as_str)
        .collect();
    assert_eq!(
        ops,
        vec![
            "stop virtax-worker.service",
            "kill --kill-who=all --signal=SIGTERM virtax-worker.service",
            "restart virtax-storage.service",
            "start virtax-worker.service",
        ]
    );
}

#[test]
fn install_node_ends_no_vmm_of_a_drained_worker_that_still_holds_a_machine() {
    let (ok, calls) = run_service_convergence_holding(
        "worker",
        &["virtax-storage.service", "virtax-worker.service"],
        &["virtax-storage.service"],
        false,
        true,
        true,
        "held\tmch_a\nregions\t1\ntaps\tvirtax-xa\n",
    );
    assert!(ok);
    assert!(
        !calls.iter().any(|c| c.starts_with("kill ")),
        "a vmm of a machine the worker holds must never be signalled: {calls:?}"
    );
}

/// What install-node.sh's `worker_holds` says on this host, with the worker
/// unit's command line as `argv`, the host module's device at `device` and the
/// files in `dir`.
fn worker_holds_here(dir: &std::path::Path, argv: &str, device: &str) -> String {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("bin dir");
    crate::stubs::executable(
        &bin.join("systemctl"),
        &format!("#!/bin/sh\n[ \"$1\" = show ] && echo '{argv}'\nexit 0\n"),
    );
    let script = crate::up::worker_holds_script()
        .expect("install-node.sh's worker_holds")
        .replace("/dev/virtax-control", device);
    let output = Command::new("bash")
        .arg("-c")
        .arg(script)
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .output()
        .expect("bash runs");
    assert!(output.status.success(), "worker_holds runs: {output:?}");
    String::from_utf8(output.stdout).expect("worker_holds says text")
}

#[test]
fn the_installer_reads_a_drained_worker_holding_a_machine_still_as_not_drained() {
    let dir = TempDir::new().expect("temp dir");
    let held = dir.path().join("held.json");
    let argv = format!(
        "{{ path=/usr/local/bin/virtax-worker ; argv[]=/usr/local/bin/virtax-worker --held {} --taps vxt-none- --network ; }}",
        held.display()
    );
    let device = dir.path().join("no-module").display().to_string();

    std::fs::write(&held, r#"{"mch_a":{"volumes":["v"]}}"#).expect("held.json");
    let holds = crate::up::WorkerHolds::parse(&worker_holds_here(dir.path(), &argv, &device))
        .expect("what the worker holds");
    assert_eq!(holds.machines, "mch_a");
    assert!(
        !holds.is_nothing(),
        "a machine held still is something: {holds:?}"
    );
    assert!(holds.summary().contains("mch_a"), "{}", holds.summary());

    std::fs::write(&held, "{}").expect("held.json");
    let holds = crate::up::WorkerHolds::parse(&worker_holds_here(dir.path(), &argv, &device))
        .expect("what the worker holds");
    assert!(
        holds.is_nothing(),
        "no machine, no region, no tap: {holds:?}"
    );

    std::fs::remove_file(&held).expect("no held.json");
    let holds = crate::up::WorkerHolds::parse(&worker_holds_here(dir.path(), &argv, &device))
        .expect("what the worker holds");
    assert!(
        holds.is_nothing(),
        "a worker without held.json holds no machine: {holds:?}"
    );

    std::fs::write(&held, "not json").expect("held.json");
    let holds = crate::up::WorkerHolds::parse(&worker_holds_here(dir.path(), &argv, &device))
        .expect("what the worker holds");
    assert_eq!(holds.machines, "?");
    assert!(
        !holds.is_nothing(),
        "what cannot be read is never nothing: {holds:?}"
    );

    std::fs::write(&held, "{}").expect("held.json");
    let with_taps = argv.replace("vxt-none-", "lo");
    let holds = crate::up::WorkerHolds::parse(&worker_holds_here(dir.path(), &with_taps, &device))
        .expect("what the worker holds");
    assert_eq!(holds.taps, "lo");
    assert!(
        !holds.is_nothing(),
        "a tap of a machine is something: {holds:?}"
    );
}

#[test]
fn install_node_refuses_a_drained_worker_that_still_holds_a_machine_before_changing_it() {
    let start = INSTALL_NODE
        .find("# A drained worker that still holds anything")
        .expect("install-node.sh refuses a worker that still holds something");
    let end = start
        + INSTALL_NODE[start..]
            .find("\nfi\n")
            .expect("the refusal ends")
        + 4;
    let refusal = &INSTALL_NODE[start..end];
    let run = |holds: &str| {
        Command::new("bash")
            .arg("-c")
            .arg(format!(
                "set -euo pipefail\nrole=worker\ndrained=1\nworker_holds() {{ printf '{holds}'; }}\n{}\n{refusal}\necho CHANGED\n",
                install_node_function("holds_nothing")
            ))
            .output()
            .expect("bash runs")
    };
    let refused = run("held\\tmch_a\\nregions\\t2\\ntaps\\tvirtax-xa\\n");
    assert!(!refused.status.success(), "{refused:?}");
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(
        said.contains("mch_a") && said.contains("nothing on it is changed"),
        "{said}"
    );
    assert!(!String::from_utf8_lossy(&refused.stdout).contains("CHANGED"));

    let went_on = run(NOTHING_HELD);
    assert!(went_on.status.success(), "{went_on:?}");
    assert!(String::from_utf8_lossy(&went_on.stdout).contains("CHANGED"));
}

#[test]
fn what_a_worker_holds_is_read_only_when_it_says_all_three() {
    assert!(crate::up::WorkerHolds::parse("held\t\nregions\t0\n").is_err());
    let unreadable = crate::up::WorkerHolds::parse("held\t\nregions\t?\ntaps\t\n").expect("parsed");
    assert!(
        !unreadable.is_nothing(),
        "regions that cannot be read are never nothing"
    );
}
