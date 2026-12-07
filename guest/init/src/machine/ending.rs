use std::future::Future;
use std::io::Read;
use std::os::fd::{IntoRawFd, OwnedFd};
use std::process::{Command, Stdio as Piped};
use std::time::{Duration, Instant};

use virtax_init_proto::init::Run;

use super::*;

const DEADLINE: Duration = Duration::from_secs(10);
const ALONE: Duration = Duration::from_secs(60);
const NOBODY: &str = "virtax-test-no-such-user";
const ALONE_VARIABLE: &str = "VIRTAX_INIT_TEST_ALONE";

fn passes_alone(test: &str) -> bool {
    let mut child = Command::new(std::env::current_exe().expect("the test's own program"))
        .args(["--exact", &format!("machine::ending::{test}"), "--ignored"])
        .args(["--test-threads=1", "--nocapture"])
        .env(ALONE_VARIABLE, "1")
        .stdout(Piped::piped())
        .spawn()
        .expect("the test's own program runs");
    let pid = child.id();
    let mut output = child.stdout.take().expect("the child's output");
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let watchdog = std::thread::spawn(move || {
        if finished.recv_timeout(ALONE).is_err() {
            // SAFETY: kill takes plain numbers; the child is not waited for until this thread ends.
            unsafe { libc::kill(pid.cast_signed(), libc::SIGKILL) };
        }
    });
    let mut said = String::new();
    let _ = output.read_to_string(&mut said);
    let _ = done.send(());
    let _ = watchdog.join();
    let _ = child.wait();
    said.contains("test result: ok. 1 passed")
}

async fn within<T>(what: &str, waited: impl Future<Output = T>) -> T {
    tokio::time::timeout(DEADLINE, waited)
        .await
        .unwrap_or_else(|_| panic!("{what} is not answered within {DEADLINE:?}"))
}

fn begun(policy: WhenItEnds) -> BeginRequest {
    BeginRequest {
        machine: "mch_test".into(),
        run: Some(Run {
            command: vec!["/bin/true".into()],
            user: Some(NOBODY.into()),
            when_it_ends: policy.into(),
            ..Run::default()
        }),
        ..BeginRequest::default()
    }
}

async fn tries(machine: &Machine, ends: &mut watch::Receiver<u32>, wanted: u32) {
    within(&format!("the command's try {wanted}"), async {
        while *ends.borrow_and_update() < wanted {
            ends.changed().await.expect("the machine is kept");
        }
    })
    .await;
    assert!(machine.state().runs >= wanted.saturating_sub(1));
}

fn said_cannot_run(machine: &Machine) -> usize {
    let line = format!("cannot run the command: the machine has no user {NOBODY}");
    machine
        .log
        .read(None)
        .0
        .iter()
        .filter(|said| said.line == line)
        .count()
}

async fn answers_again_and_stops(machine: &Arc<Machine>) {
    drop(within("a begin that comes again", machine.serial.lock()).await);
    stops(machine).await;
}

async fn stops(machine: &Arc<Machine>) {
    let answer = within("stop", machine.stop(1.0)).await;
    assert!(answer.stopped);
    let runs = machine.state().runs;
    tokio::time::sleep(AGAIN * 3).await;
    assert_eq!(
        machine.state().runs,
        runs,
        "nothing is run once the machine stops"
    );
}

async fn first_run_cannot_start(policy: WhenItEnds) {
    let machine = Machine::booted(Handoff {
        begun: Some(begun(policy)),
        ..Handoff::default()
    });
    let mut ends = machine.ends.subscribe();
    let started = Instant::now();
    within("begin's first run", async {
        let _serial = machine.serial.lock().await;
        machine.run().await;
    })
    .await;
    tries(&machine, &mut ends, 3).await;
    assert!(
        started.elapsed() >= AGAIN * 2,
        "the tries are {AGAIN:?} apart"
    );
    answers_again_and_stops(&machine).await;
    assert_eq!(said_cannot_run(&machine), machine.state().runs as usize);
    assert_eq!(
        *machine.ends.borrow(),
        machine.state().runs,
        "one end for each run"
    );
}

async fn restart_cannot_start(policy: WhenItEnds) {
    #[expect(
        clippy::zombie_processes,
        reason = "the machine's own reaper waits for it"
    )]
    let mut child = Command::new("/bin/sh")
        .args(["-c", "read line; exit 3"])
        .stdin(Piped::piped())
        .stdout(Piped::piped())
        .stderr(Piped::piped())
        .spawn()
        .expect("sh runs");
    let pid = i32::try_from(child.id()).expect("a pid");
    // SAFETY: pidfd_open takes plain numbers and returns a new descriptor or -1.
    let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    let pidfd = i32::try_from(pidfd).expect("a descriptor");
    assert!(pidfd >= 0, "{}", io::Error::last_os_error());
    let output = OwnedFd::from(child.stdout.take().expect("the output")).into_raw_fd();
    let errors = OwnedFd::from(child.stderr.take().expect("the errors")).into_raw_fd();
    let input = child.stdin.take().expect("the input");
    let machine = Machine::resume(Handoff {
        begun: Some(begun(policy)),
        runs: 1,
        command: Some(handoff::Command {
            pid,
            pidfd,
            output,
            errors,
            ended: None,
        }),
        ..Handoff::default()
    });
    let mut ends = machine.ends.subscribe();
    drop(input);
    tries(&machine, &mut ends, 2).await;
    stops(&machine).await;
    assert_eq!(said_cannot_run(&machine), machine.state().runs as usize - 1);
    assert_eq!(
        *machine.ends.borrow(),
        machine.state().runs,
        "one end for each run"
    );
}

async fn first_run_cannot_start_and_stops(policy: WhenItEnds) {
    let machine = Machine::booted(Handoff {
        begun: Some(begun(policy)),
        ..Handoff::default()
    });
    within("begin's first run", async {
        let _serial = machine.serial.lock().await;
        machine.run().await;
    })
    .await;
    within("the machine going off", async {
        while !machine.state().stopping {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    tokio::time::sleep(AGAIN * 2).await;
    assert_eq!(machine.state().runs, 1, "the command is not tried again");
}

fn alone() -> bool {
    std::env::var_os(ALONE_VARIABLE).is_some()
}

macro_rules! alone {
    ($test:ident, $inside:ident, $scenario:ident, $policy:expr) => {
        #[test]
        fn $test() {
            assert!(
                passes_alone(stringify!($inside)),
                "{} failed in a process of its own",
                stringify!($inside)
            );
        }

        #[tokio::test(flavor = "multi_thread")]
        #[ignore = "run in a process of its own: init's children are reaped with waitpid(-1)"]
        async fn $inside() {
            if alone() {
                $scenario($policy).await;
            }
        }
    };
}

alone!(
    begin_is_answered_when_the_first_run_cannot_start_under_restart,
    inside_first_run_cannot_start_under_restart,
    first_run_cannot_start,
    WhenItEnds::Restart
);
alone!(
    begin_is_answered_when_the_first_run_cannot_start_under_restart_on_failure,
    inside_first_run_cannot_start_under_restart_on_failure,
    first_run_cannot_start,
    WhenItEnds::RestartOnFailure
);
alone!(
    stop_is_answered_when_a_restart_cannot_start_under_restart,
    inside_restart_cannot_start_under_restart,
    restart_cannot_start,
    WhenItEnds::Restart
);
alone!(
    stop_is_answered_when_a_restart_cannot_start_under_restart_on_failure,
    inside_restart_cannot_start_under_restart_on_failure,
    restart_cannot_start,
    WhenItEnds::RestartOnFailure
);
alone!(
    a_first_run_that_cannot_start_under_stop_stops_the_machine,
    inside_first_run_cannot_start_under_stop,
    first_run_cannot_start_and_stops,
    WhenItEnds::Stop
);
