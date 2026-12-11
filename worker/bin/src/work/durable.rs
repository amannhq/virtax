//! A file this worker reads again when it starts, replaced whole: written
//! beside itself as `.new` and renamed over it, so that a reader finds the
//! old file or the new one. Synced, the bytes reach the disk before the
//! rename and the rename before the next write, so that a host that loses
//! its power comes back with one of the two, never an empty or a cut file.
//! Inside a move's held-still window a sync would hold the guest still for
//! longer: a write there is not synced, and the files are synced as the
//! window ends.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeping {
    Synced,
    InHeldStill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Starts,
    Ends,
}

pub trait Steps: Send + Sync {
    fn write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()>;
    fn sync(&self, path: &Path) -> std::io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()>;
    fn remove(&self, path: &Path) -> std::io::Result<()>;
    fn held_still(&self, _edge: Edge) {}
}

pub struct Disk;

impl Steps for Disk {
    fn write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        std::fs::write(path, bytes)
    }

    fn sync(&self, path: &Path) -> std::io::Result<()> {
        std::fs::File::open(path)?.sync_all()
    }

    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::rename(from, to)
    }

    fn remove(&self, path: &Path) -> std::io::Result<()> {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            done => done,
        }
    }
}

pub fn replace(
    steps: &dyn Steps,
    path: &Path,
    bytes: &[u8],
    keeping: Keeping,
) -> std::io::Result<()> {
    let temporary = PathBuf::from(format!("{}.new", path.display()));
    steps.write(&temporary, bytes)?;
    match keeping {
        Keeping::Synced => {
            steps.sync(&temporary)?;
            steps.rename(&temporary, path)?;
            steps.sync(directory_of(path))
        }
        Keeping::InHeldStill => steps.rename(&temporary, path),
    }
}

pub fn remove(steps: &dyn Steps, path: &Path, keeping: Keeping) -> std::io::Result<()> {
    steps.remove(path)?;
    match keeping {
        Keeping::Synced => steps.sync(directory_of(path)),
        Keeping::InHeldStill => Ok(()),
    }
}

/// Syncs `files` that are there, then the directory of the first, as a
/// held-still window ends: what was written in it unsynced is then on disk.
pub fn settle(steps: &dyn Steps, files: &[&Path]) -> std::io::Result<()> {
    for file in files {
        if file.exists() {
            steps.sync(file)?;
        }
    }
    match files.first() {
        Some(first) => steps.sync(directory_of(first)),
        None => Ok(()),
    }
}

fn directory_of(path: &Path) -> &Path {
    match path.parent() {
        Some(directory) if !directory.as_os_str().is_empty() => directory,
        _ => Path::new("."),
    }
}

#[cfg(test)]
pub mod recording {
    use std::sync::Mutex;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Step {
        Write(PathBuf),
        Sync(PathBuf),
        Rename(PathBuf, PathBuf),
        Remove(PathBuf),
        HeldStill(Edge),
    }

    /// Does each step on disk, as [`Disk`] does, and records it.
    #[derive(Default)]
    pub struct Recording(Mutex<Vec<Step>>);

    impl Recording {
        pub fn steps(&self) -> Vec<Step> {
            self.0.lock().unwrap().clone()
        }

        fn record(&self, step: Step) {
            self.0.lock().unwrap().push(step);
        }

        /// The first held-still window recorded: nothing is synced between
        /// its edges, something is written in it, and the first steps after
        /// its end sync `held` and then its directory.
        pub fn held_still_window_holds(&self, held: &Path) {
            let steps = self.steps();
            let starts = steps
                .iter()
                .position(|step| *step == Step::HeldStill(Edge::Starts))
                .unwrap_or_else(|| panic!("no held-still window starts: {steps:?}"));
            let ends = starts
                + steps[starts..]
                    .iter()
                    .position(|step| *step == Step::HeldStill(Edge::Ends))
                    .unwrap_or_else(|| panic!("the held-still window never ends: {steps:?}"));
            let within = &steps[starts..ends];
            assert!(
                !within.iter().any(|step| matches!(step, Step::Sync(_))),
                "nothing is synced while the machine is held still: {within:?}"
            );
            assert!(
                within
                    .iter()
                    .any(|step| matches!(step, Step::Rename(_, to) if to == held)),
                "held.json is written while the machine is held still: {within:?}"
            );
            assert_eq!(
                steps.get(ends + 1),
                Some(&Step::Sync(held.to_owned())),
                "held.json is synced as the window ends: {:?}",
                &steps[ends..]
            );
            assert!(
                steps[ends + 1..]
                    .iter()
                    .take(3)
                    .any(|step| *step == Step::Sync(directory_of(held).to_owned())),
                "its directory is synced as the window ends: {:?}",
                &steps[ends..]
            );
        }
    }

    impl Steps for Recording {
        fn write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            self.record(Step::Write(path.to_owned()));
            Disk.write(path, bytes)
        }

        fn sync(&self, path: &Path) -> std::io::Result<()> {
            self.record(Step::Sync(path.to_owned()));
            Disk.sync(path)
        }

        fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
            self.record(Step::Rename(from.to_owned(), to.to_owned()));
            Disk.rename(from, to)
        }

        fn remove(&self, path: &Path) -> std::io::Result<()> {
            self.record(Step::Remove(path.to_owned()));
            Disk.remove(path)
        }

        fn held_still(&self, edge: Edge) {
            self.record(Step::HeldStill(edge));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::recording::{Recording, Step};
    use super::*;

    #[test]
    fn a_synced_file_reaches_the_disk_before_its_rename_and_the_rename_after() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("held.json");
        let recording = Recording::default();
        replace(&recording, &path, b"{}", Keeping::Synced).unwrap();
        let new = directory.path().join("held.json.new");
        assert_eq!(
            recording.steps(),
            [
                Step::Write(new.clone()),
                Step::Sync(new.clone()),
                Step::Rename(new, path.clone()),
                Step::Sync(directory.path().to_owned()),
            ]
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"{}");
    }

    #[test]
    fn a_file_written_in_a_held_still_window_is_renamed_without_a_sync() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("held.json");
        let recording = Recording::default();
        replace(&recording, &path, b"{}", Keeping::InHeldStill).unwrap();
        let new = directory.path().join("held.json.new");
        assert_eq!(
            recording.steps(),
            [Step::Write(new.clone()), Step::Rename(new, path)]
        );
    }

    #[test]
    fn a_removed_file_is_gone_from_its_directory_on_disk_when_synced() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("left-over.json");
        std::fs::write(&path, b"{}").unwrap();
        let recording = Recording::default();
        remove(&recording, &path, Keeping::Synced).unwrap();
        assert_eq!(
            recording.steps(),
            [
                Step::Remove(path.clone()),
                Step::Sync(directory.path().to_owned())
            ]
        );
        assert!(!path.exists());
    }

    #[test]
    fn a_window_s_end_syncs_the_files_there_and_their_directory() {
        let directory = tempfile::tempdir().unwrap();
        let held = directory.path().join("held.json");
        let record = directory.path().join("left-over.json");
        std::fs::write(&held, b"{}").unwrap();
        let recording = Recording::default();
        settle(&recording, &[&held, &record]).unwrap();
        assert_eq!(
            recording.steps(),
            [Step::Sync(held), Step::Sync(directory.path().to_owned())]
        );
    }

    #[test]
    fn a_failed_sync_leaves_the_old_file_in_place() {
        struct Failing;
        impl Steps for Failing {
            fn write(&self, _: &Path, _: &[u8]) -> std::io::Result<()> {
                Ok(())
            }
            fn sync(&self, _: &Path) -> std::io::Result<()> {
                Err(std::io::Error::other("the disk is gone"))
            }
            fn rename(&self, _: &Path, _: &Path) -> std::io::Result<()> {
                panic!("renamed after a failed sync")
            }
            fn remove(&self, _: &Path) -> std::io::Result<()> {
                Ok(())
            }
        }
        assert!(replace(&Failing, Path::new("/w/held.json"), b"{}", Keeping::Synced).is_err());
    }
}
