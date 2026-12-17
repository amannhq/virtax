use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use tempfile::TempDir;

const STORAGE_UNIT: &str = include_str!("../node/systemd/virtax-storage.service");
const WORKER_UNIT: &str = include_str!("../node/systemd/virtax-worker.service");

fn sh(script: &str) -> String {
    let output = Command::new("sh")
        .arg("-c")
        .arg(script)
        .output()
        .expect("sh runs");
    assert!(
        output.status.success(),
        "{script}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn without(text: &str, keys: &[&str]) -> String {
    text.lines()
        .filter(|line| !keys.iter().any(|key| line.starts_with(key)))
        .map(|line| format!("{line}\n"))
        .collect()
}

#[test]
fn the_storage_server_has_no_start_limit_and_brings_the_worker_up_with_it() {
    assert!(
        STORAGE_UNIT.contains("\nStartLimitIntervalSec=0\n"),
        "{STORAGE_UNIT}"
    );
    assert!(
        STORAGE_UNIT.contains("\nWants=network-online.target virtax-worker.service\n"),
        "{STORAGE_UNIT}"
    );
    assert!(
        WORKER_UNIT.contains("\nRequires=virtax-storage.service\n")
            && WORKER_UNIT.contains("After=network-online.target virtax-storage.service\n"),
        "{WORKER_UNIT}"
    );
}

/// The two units as the installer writes them, under this machine's own
/// systemd, each named for this test alone and with stand-in programs: a
/// storage server whose pool target is not reachable yet fails, is started
/// again by systemd until the target answers, and the worker, whose start
/// failed with it, is up once the storage server is. Skipped, and said, on a
/// machine that no systemd manages.
#[test]
#[ignore = "needs root and a machine systemd manages: ./check runs it with sudo"]
fn as_root_a_storage_server_whose_target_comes_late_brings_the_worker_up_when_it_starts() {
    let test =
        "as_root_a_storage_server_whose_target_comes_late_brings_the_worker_up_when_it_starts";
    if !Path::new("/run/systemd/system").is_dir() {
        eprintln!("SKIPPED {test}: no systemd manages this machine");
        return;
    }
    let units = Path::new("/run/systemd/system");
    let own = format!("vxunits-{}", std::process::id());
    let dir = TempDir::new().expect("a directory");
    let at = dir.path().display().to_string();
    let reachable = dir.path().join("reachable");
    let storage_program = dir.path().join("storage");
    std::fs::write(
        &storage_program,
        format!(
            "#!/bin/sh\n[ -e {reachable} ] || {{ echo 'the target is not reachable yet' >&2; exit 1; }}\n\
             exec python3 -c 'import socket, sys, time\nkept = []\nfor path in sys.argv[1:]:\n    s = socket.socket(socket.AF_UNIX)\n    s.bind(path)\n    s.listen()\n    kept.append(s)\ntime.sleep(1e9)' {at}/link.sock {at}/blocks.sock\n",
            reachable = reachable.display()
        ),
    )
    .expect("the storage stand-in");
    sh(&format!("chmod 0755 {}", storage_program.display()));
    let named = |text: &str| {
        text.replace("virtax-storage.service", &format!("{own}-storage.service"))
            .replace("virtax-worker.service", &format!("{own}-worker.service"))
            .replace("/run/virtax/storage/", &format!("{at}/"))
    };
    let storage = without(
        &named(STORAGE_UNIT),
        &["RuntimeDirectory", "StateDirectory", "ExecStart="],
    )
    .replace(
        "[Service]\n",
        &format!("[Service]\nExecStart={}\n", storage_program.display()),
    );
    let worker = without(
        &named(WORKER_UNIT),
        &[
            "RuntimeDirectory",
            "StateDirectory",
            "EnvironmentFile",
            "ExecStartPre",
            "ExecStart=",
        ],
    )
    .replace("[Service]\n", "[Service]\nExecStart=/bin/sleep infinity\n");
    assert!(
        storage.contains(&format!(
            "ExecStartPost=/bin/sh -c 'for _ in $(seq 1 300); do [ -S {at}/link.sock ]"
        )),
        "{storage}"
    );
    let written = [
        (format!("{own}-storage.service"), storage),
        (format!("{own}-worker.service"), worker),
    ];
    for (name, text) in &written {
        std::fs::write(units.join(name), text).expect("a unit");
    }
    let manager = |what: &str| sh(&format!("systemctl {what}"));
    let state = |unit: &str| {
        Command::new("systemctl")
            .args(["is-active", &format!("{own}-{unit}.service")])
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .unwrap_or_default()
    };
    let restarts = || {
        manager(&format!("show -p NRestarts --value {own}-storage.service"))
            .trim()
            .parse::<u32>()
            .unwrap_or(0)
    };
    let until = |what: &dyn Fn() -> bool, most: Duration| {
        let start = Instant::now();
        while !what() && start.elapsed() < most {
            std::thread::sleep(Duration::from_millis(200));
        }
        what()
    };
    let outcome = std::panic::catch_unwind(|| {
        manager("daemon-reload");
        manager(&format!("start --no-block {own}-worker.service"));
        assert!(
            until(&|| restarts() >= 1, Duration::from_secs(90)),
            "the storage server failed and was started again"
        );
        assert_ne!(
            state("worker"),
            "active",
            "the worker waits for the storage server"
        );
        std::fs::write(&reachable, "").expect("the target answers");
        assert!(
            until(&|| state("storage") == "active", Duration::from_secs(90)),
            "the storage server is up once the target answers"
        );
        assert!(
            until(&|| state("worker") == "active", Duration::from_secs(10)),
            "the worker is up once the storage server is"
        );
    });
    drop(
        Command::new("systemctl")
            .arg("stop")
            .args(written.iter().map(|(name, _)| name.as_str()))
            .output(),
    );
    drop(
        Command::new("systemctl")
            .arg("reset-failed")
            .args(written.iter().map(|(name, _)| name.as_str()))
            .output(),
    );
    for (name, _) in &written {
        drop(std::fs::remove_file(units.join(name)));
    }
    drop(Command::new("systemctl").arg("daemon-reload").output());
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}
