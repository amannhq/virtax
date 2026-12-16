//! The speaker as one of the worker's programs for a run: started by the
//! worker in a process group of its own, so that it outlives a restart of
//! the worker's program, found again by the next one, and started anew when
//! the worker's program or its configuration changed.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::Context;
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use tokio_util::sync::CancellationToken;

use crate::services::host::started_at;

const WATCH: Duration = Duration::from_secs(1);
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
const STEADY: Duration = Duration::from_secs(60);
const ENDING_AT_MOST: Duration = Duration::from_secs(10);

/// How the speaker is run: the worker's own program, with the worker's
/// configuration, and where it is found again.
#[derive(Clone, Debug)]
pub struct Program {
    pub program: PathBuf,
    pub config: PathBuf,
    pub socket: PathBuf,
    pub pins: PathBuf,
    pub pid: PathBuf,
}

enum Running {
    Child(Child),
    Found(u32),
}

impl Running {
    fn pid(&self) -> u32 {
        match self {
            Self::Child(child) => child.id(),
            Self::Found(pid) => *pid,
        }
    }

    fn ended(&mut self) -> Option<String> {
        match self {
            Self::Child(child) => match child.try_wait() {
                Ok(Some(status)) => Some(status.to_string()),
                Ok(None) => None,
                Err(error) => Some(error.to_string()),
            },
            Self::Found(pid) => started_at(*pid).is_none().then(|| "it is gone".to_owned()),
        }
    }
}

/// What the pid file holds of the speaker it names.
#[derive(Debug, PartialEq, Eq)]
struct Kept {
    pid: u32,
    started: u64,
    configured: u64,
    program: u64,
}

impl Kept {
    fn read(file: &Path) -> Option<Self> {
        let text = fs::read_to_string(file).ok()?;
        let mut words = text.split_whitespace();
        let kept = Self {
            pid: words.next()?.parse().ok()?,
            started: words.next()?.parse().ok()?,
            configured: words.next()?.parse().ok()?,
            program: words.next()?.parse().ok()?,
        };
        (started_at(kept.pid)? == kept.started).then_some(kept)
    }

    fn write(&self, file: &Path) -> std::io::Result<()> {
        if let Some(directory) = file.parent() {
            fs::create_dir_all(directory)?;
        }
        fs::write(
            file,
            format!(
                "{} {} {} {}\n",
                self.pid, self.started, self.configured, self.program
            ),
        )
    }
}

/// Whether process `pid` still runs: there, and not ended waiting to be
/// reaped.
fn runs(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .and_then(|(_, after)| after.split_whitespace().next())
            .is_some_and(|state| state != "Z")
    })
}

/// Ends the speaker `pid`: asked first, and made to after
/// [`ENDING_AT_MOST`]. It keeps what it announced on the switches, which
/// keep it while it is restarted.
fn end(pid: u32) {
    let Ok(raw) = i32::try_from(pid) else {
        return;
    };
    let target = Pid::from_raw(raw);
    if kill(target, Signal::SIGTERM).is_err() {
        return;
    }
    let asked = Instant::now();
    while runs(pid) && asked.elapsed() < ENDING_AT_MOST {
        std::thread::sleep(Duration::from_millis(50));
    }
    if runs(pid) {
        tracing::warn!(
            pid = raw,
            "the speaker did not end when asked; it is made to"
        );
        let _ = kill(target, Signal::SIGKILL);
    }
}

impl Program {
    /// The program file as it is now: a program installed anew is another
    /// file, though at the same path.
    fn installed(&self) -> anyhow::Result<u64> {
        let found = fs::metadata(&self.program)
            .with_context(|| format!("{} cannot be found", self.program.display()))?;
        let mut hasher = DefaultHasher::new();
        (found.dev(), found.ino()).hash(&mut hasher);
        Ok(hasher.finish())
    }

    fn configured(&self) -> anyhow::Result<u64> {
        let text = fs::read(&self.config)
            .with_context(|| format!("{} cannot be read", self.config.display()))?;
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        Ok(hasher.finish())
    }

    /// The speaker that runs from before when it is of this worker's program
    /// and configuration; else one started now, the one from before ended
    /// first.
    fn run(&self) -> anyhow::Result<Running> {
        let configured = self.configured()?;
        let program = self.installed()?;
        if let Some(kept) = Kept::read(&self.pid) {
            let same_program = kept.program == program;
            if same_program && kept.configured == configured {
                tracing::info!(pid = kept.pid, "found the speaker running");
                return Ok(Running::Found(kept.pid));
            }
            tracing::info!(
                pid = kept.pid,
                same_program,
                "the speaker runs from another program or configuration; it is started anew"
            );
            end(kept.pid);
        }
        let child = Command::new(&self.program)
            .arg("speaker")
            .arg("--config")
            .arg(&self.config)
            .arg("--at")
            .arg(&self.socket)
            .arg("--pins")
            .arg(&self.pins)
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .with_context(|| format!("{} could not be started", self.program.display()))?;
        let pid = child.id();
        let started = started_at(pid).context("the speaker ended at once")?;
        Kept {
            pid,
            started,
            configured,
            program,
        }
        .write(&self.pid)?;
        tracing::info!(pid, "the speaker is started");
        Ok(Running::Child(child))
    }

    /// Keeps the speaker running until `stop`, and leaves it running then.
    pub async fn keep(self, stop: CancellationToken) {
        let mut pause = FIRST_PAUSE;
        loop {
            let started = {
                let program = self.clone();
                tokio::task::spawn_blocking(move || program.run()).await
            };
            match started {
                Ok(Ok(mut running)) => {
                    let since = Instant::now();
                    let ended = loop {
                        if let Some(ended) = running.ended() {
                            break ended;
                        }
                        tokio::select! {
                            () = stop.cancelled() => return,
                            () = tokio::time::sleep(WATCH) => {}
                        }
                    };
                    let _ = fs::remove_file(&self.pid);
                    tracing::warn!(
                        pid = running.pid(),
                        ended,
                        "the speaker ended; it is started again"
                    );
                    if since.elapsed() >= STEADY {
                        pause = FIRST_PAUSE;
                    }
                }
                Ok(Err(why)) => tracing::error!("the speaker cannot be started: {why:#}"),
                Err(error) => tracing::error!("the speaker cannot be started: {error}"),
            }
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(pause) => {}
            }
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }
}

/// Ends a speaker left running from before by a worker whose host had an
/// endpoint then: a worker whose host has none runs no speaker.
pub fn end_any(pid: &Path) {
    if let Some(kept) = Kept::read(pid) {
        tracing::info!(
            pid = kept.pid,
            "a speaker runs from before though this host has no endpoint now; it is ended"
        );
        end(kept.pid);
    }
    let _ = fs::remove_file(pid);
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::{Kept, Program, Running, end};

    fn program(directory: &std::path::Path) -> Program {
        let script = directory.join("speaker");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = directory.join("worker.toml");
        std::fs::write(&config, "[own]\n").unwrap();
        Program {
            program: script,
            config,
            socket: directory.join("speaker.sock"),
            pins: directory.join("pins"),
            pid: directory.join("worker/speaker.pid"),
        }
    }

    #[test]
    fn the_speaker_is_found_again_and_started_anew_once_its_configuration_changed() {
        let directory = tempfile::tempdir().unwrap();
        let program = program(directory.path());
        let Running::Child(mut first) = program.run().unwrap() else {
            panic!("nothing ran before, so it is started");
        };
        let kept = Kept::read(&program.pid).expect("its pid is kept");
        assert_eq!(kept.pid, first.id());

        let found = program.run().unwrap();
        assert!(
            matches!(found, Running::Found(pid) if pid == first.id()),
            "the same program and configuration find it running"
        );

        std::fs::write(&program.config, "[own]\nchanged = true\n").unwrap();
        let Running::Child(mut second) = program.run().unwrap() else {
            panic!("another configuration starts it anew");
        };
        assert_ne!(second.id(), first.id());
        assert!(first.wait().is_ok(), "the one from before was ended");

        let installed = directory.path().join("speaker.new");
        std::fs::copy(&program.program, &installed).unwrap();
        std::fs::rename(&installed, &program.program).unwrap();
        let Running::Child(mut third) = program.run().unwrap() else {
            panic!("a program installed anew starts it anew");
        };
        assert!(second.wait().is_ok(), "the one from before was ended");
        end(third.id());
        let _ = third.wait();
    }
}
