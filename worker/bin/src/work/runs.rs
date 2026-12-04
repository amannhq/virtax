//! Whether this worker has run each machine's guest since the machine came
//! here, as control asks before it brings a moved machine back (Reach.Runs),
//! and the machines this worker said it does not run. Such a saying is a
//! promise that the cluster acts on: from then on this worker takes nothing
//! more of that machine and never runs it, until the cluster places the
//! machine on it anew. The promises are kept in a file beside the worker's
//! other files, so that a worker started again keeps them too.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::bail;
use serde::{Deserialize, Serialize};

use crate::names::{MachineId, NodeName};
use crate::state::State;

/// What this worker knows of one machine's guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Guest {
    /// Its guest is being started or resumed here now.
    Starting,
    /// Its guest has run here since the machine came here.
    Ran,
    /// A vmm found here after this worker started again holds it paused:
    /// whether its guest ran here is not known.
    Unknown,
}

/// What this worker answers when asked whether it runs a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Its guest has run here since it came.
    Runs,
    /// It has no vmm here, or one that holds it only built ahead or landed
    /// and never let run: it surely does not run here, and keeps to that.
    DoesNot,
    /// This worker cannot tell.
    CannotTell,
    /// Its guest is being started here now: ask again in a moment.
    Starting,
}

/// A promise that this worker does not run a machine: it ends once this
/// worker's view has shown the machine neither on it nor moving to it (the
/// cluster brought it back, or placed it elsewhere) and then on it or moving
/// to it again (placed on it anew).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Promise {
    seen_elsewhere: bool,
}

#[derive(Debug, Default)]
pub struct RunsHere {
    guests: BTreeMap<MachineId, Guest>,
    promised: BTreeMap<MachineId, Promise>,
    path: Option<PathBuf>,
}

/// Shared between the worker and whoever answers for it.
pub type Runs = Arc<Mutex<RunsHere>>;

fn lock(runs: &Runs) -> std::sync::MutexGuard<'_, RunsHere> {
    runs.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Where the promises are kept: beside the file of what the worker holds.
pub fn path(held: &Path) -> PathBuf {
    held.with_file_name("said-not.json")
}

impl RunsHere {
    fn keep(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let kept = if self.promised.is_empty() {
            match std::fs::remove_file(path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            }
        } else {
            let fresh = path.with_extension("json.new");
            serde_json::to_vec(&self.promised)
                .map_err(std::io::Error::other)
                .and_then(|bytes| {
                    let mut file = std::fs::File::create(&fresh)?;
                    std::io::Write::write_all(&mut file, &bytes)?;
                    file.sync_all()
                })
                .and_then(|()| std::fs::rename(&fresh, path))
                .and_then(|()| match path.parent() {
                    Some(directory) => std::fs::File::open(directory)?.sync_all(),
                    None => Ok(()),
                })
        };
        if let Err(error) = kept {
            tracing::error!(path = %path.display(), "the machines this worker said it does not run are not kept: {error}");
        }
    }
}

/// Keeps the promises at `path` from now on, and takes those kept there before
/// (as a worker started again finds them).
pub fn kept_at(runs: &Runs, path: PathBuf) {
    let found: BTreeMap<MachineId, Promise> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut here = lock(runs);
    for (id, promise) in found {
        tracing::info!(%id, "this worker said it does not run the machine, before it started again: it keeps to that");
        here.promised.entry(id).or_insert(promise);
    }
    here.path = Some(path);
}

/// What this worker answers of `id` now. An answer that it does not run it is
/// a promise, made under the same lock that a start of its guest takes.
pub fn answer(runs: &Runs, id: &MachineId) -> Answer {
    let mut here = lock(runs);
    match here.guests.get(id) {
        Some(Guest::Ran) => Answer::Runs,
        Some(Guest::Unknown) => Answer::CannotTell,
        Some(Guest::Starting) => Answer::Starting,
        None => {
            if !here.promised.contains_key(id) {
                here.promised.insert(id.clone(), Promise::default());
                here.keep();
                tracing::info!(%id, "this worker says it does not run the machine: it takes nothing more of it and never runs it until it is placed here anew");
            }
            Answer::DoesNot
        }
    }
}

/// Refuses whatever this worker would take of `id` (what is sent of it, or
/// the call to run it) while it has promised not to run it.
pub fn takes(runs: &Runs, id: &MachineId) -> Result<(), String> {
    match lock(runs).promised.contains_key(id) {
        true => Err(format!(
            "this worker said it does not run machine {id}: it takes nothing more of it until the cluster places it here anew"
        )),
        false => Ok(()),
    }
}

/// Whether `id`'s guest may be started or resumed here now: never while this
/// worker has promised not to run it; otherwise it is starting.
pub fn may_start(runs: &Runs, id: &MachineId) -> anyhow::Result<()> {
    let mut here = lock(runs);
    if here.promised.contains_key(id) {
        bail!(
            "this worker said it does not run the machine, and the cluster has not placed it here anew: its guest is not started"
        );
    }
    if here.guests.get(id) != Some(&Guest::Ran) {
        here.guests.insert(id.clone(), Guest::Starting);
    }
    Ok(())
}

/// `id`'s start or resume is over: its guest runs (`ran`), or it was left
/// paused or not started at all, and has not run here.
pub fn started(runs: &Runs, id: &MachineId, ran: bool) {
    let mut here = lock(runs);
    match ran {
        true => {
            here.guests.insert(id.clone(), Guest::Ran);
        }
        false => {
            if here.guests.get(id) == Some(&Guest::Starting) {
                here.guests.remove(id);
            }
        }
    }
}

/// A vmm found here holds `id` with its guest running, or paused.
pub fn found(runs: &Runs, id: &MachineId, running: bool) {
    let guest = if running { Guest::Ran } else { Guest::Unknown };
    lock(runs).guests.insert(id.clone(), guest);
}

/// `id` is no longer held here: whatever was known of its guest is over.
pub fn gone(runs: &Runs, id: &MachineId) {
    lock(runs).guests.remove(id);
}

/// Follows each promise with this worker's view, read with `view` only after
/// the promises are, so that it is never a view from before one was made: a
/// promise ends once the view has shown its machine neither on this worker nor
/// moving to it, and then on it or moving to it again; or once the machine is
/// gone from the cluster.
pub fn follow(runs: &Runs, view: impl FnOnce() -> Arc<State>, node: &NodeName) {
    if lock(runs).promised.is_empty() {
        return;
    }
    let state = view();
    let mut here = lock(runs);
    let before = here.promised.clone();
    here.promised.retain(|id, promise| {
        let Some(machine) = state.machines.get(id) else {
            return false;
        };
        let toward = machine.on.as_ref() == Some(node) || machine.moving.as_ref() == Some(node);
        match (promise.seen_elsewhere, toward) {
            (false, false) => {
                promise.seen_elsewhere = true;
                true
            }
            (true, true) => {
                tracing::info!(%id, "the cluster places the machine here anew: what this worker said of it is over");
                false
            }
            _ => true,
        }
    });
    if here.promised != before {
        here.keep();
    }
}

#[cfg(test)]
pub fn promised(runs: &Runs, id: &MachineId) -> bool {
    lock(runs).promised.contains_key(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> MachineId {
        MachineId::from("m")
    }

    #[test]
    fn each_answer_follows_what_this_worker_did_with_the_guest() {
        let runs = Runs::default();
        may_start(&runs, &id()).unwrap();
        assert_eq!(answer(&runs, &id()), Answer::Starting);
        started(&runs, &id(), true);
        assert_eq!(answer(&runs, &id()), Answer::Runs);
        may_start(&runs, &id()).unwrap();
        started(&runs, &id(), false);
        assert_eq!(
            answer(&runs, &id()),
            Answer::Runs,
            "a resume that fails does not undo that it ran"
        );
        gone(&runs, &id());
        found(&runs, &id(), false);
        assert_eq!(
            answer(&runs, &id()),
            Answer::CannotTell,
            "found paused after a restart"
        );
        found(&runs, &id(), true);
        assert_eq!(answer(&runs, &id()), Answer::Runs);
        let other = MachineId::from("never-run");
        may_start(&runs, &other).unwrap();
        started(&runs, &other, false);
        assert_eq!(
            answer(&runs, &other),
            Answer::DoesNot,
            "built ahead or landed, never let run"
        );
    }

    #[test]
    fn a_promise_refuses_everything_until_the_machine_is_placed_here_anew_and_survives_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let file = path(&directory.path().join("held.json"));
        let runs = Runs::default();
        kept_at(&runs, file.clone());
        assert_eq!(answer(&runs, &id()), Answer::DoesNot);
        assert!(takes(&runs, &id()).is_err());
        assert!(may_start(&runs, &id()).is_err());
        let again = Runs::default();
        kept_at(&again, file.clone());
        assert!(
            promised(&again, &id()),
            "a worker started again keeps to it"
        );
        let mut state = State::new(64 << 20, Vec::new());
        let here = NodeName::from("worker-1");
        let place = |state: &mut State, on: &str, moving: Option<&str>| {
            let machine = state
                .machines
                .entry(id())
                .or_insert_with(|| crate::state::Machine {
                    most: None,
                    shape: crate::state::Shape {
                        cpus: 1,
                        memory: 1 << 20,
                        boot: "root".into(),
                        nets: Vec::new(),
                    },
                    boot: crate::state::Boot::Kernel {
                        kernel: "/kernel".into(),
                        command_line: String::new(),
                        assets: None,
                    },
                    disks: Vec::new(),
                    on: None,
                    phase: crate::state::Phase::Running,
                    wanted: crate::state::Phase::Running,
                    from: None,
                    regions: Vec::new(),
                    moving: None,
                    gently: None,
                    held_still_at_most: None,
                    begin: None,
                });
            machine.on = Some(NodeName::from(on));
            machine.moving = moving.map(NodeName::from);
        };
        place(&mut state, "worker-0", Some("worker-1"));
        follow(&again, || Arc::new(state.clone()), &here);
        assert!(
            promised(&again, &id()),
            "a view from before the switch ends nothing"
        );
        place(&mut state, "worker-1", None);
        follow(&again, || Arc::new(state.clone()), &here);
        assert!(promised(&again, &id()), "still on its way here");
        place(&mut state, "worker-0", None);
        follow(&again, || Arc::new(state.clone()), &here);
        assert!(
            promised(&again, &id()),
            "brought back: nothing is taken yet"
        );
        assert!(takes(&again, &id()).is_err());
        place(&mut state, "worker-0", Some("worker-1"));
        follow(&again, || Arc::new(state.clone()), &here);
        assert!(!promised(&again, &id()), "moved here anew: it is over");
        assert!(takes(&again, &id()).is_ok());
        assert!(!file.exists(), "and nothing is kept for it");
    }
}
