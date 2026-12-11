//! A file this worker reads again when it starts, replaced whole: written
//! beside itself as `.new` and renamed over it, so that a reader finds the
//! old file or the new one. Synced, the bytes reach the disk before the
//! rename and the rename before the next write, so that a host that loses
//! its power comes back with one of the two, never an empty or a cut file.
//! Inside a move's held-still window a sync would hold the guest still for
//! longer, so a write there is not synced.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeping {
    Synced,
    InHeldStill,
}

pub trait Steps {
    fn write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()>;
    fn sync(&self, path: &Path) -> std::io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()>;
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
}

pub fn replace(
    steps: &impl Steps,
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

fn directory_of(path: &Path) -> &Path {
    match path.parent() {
        Some(directory) if !directory.as_os_str().is_empty() => directory,
        _ => Path::new("."),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Step {
        Write(PathBuf, Vec<u8>),
        Sync(PathBuf),
        Rename(PathBuf, PathBuf),
    }

    #[derive(Default)]
    struct Recorded(Mutex<Vec<Step>>);

    impl Recorded {
        fn steps(&self) -> Vec<Step> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Steps for Recorded {
        fn write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            self.0
                .lock()
                .unwrap()
                .push(Step::Write(path.to_owned(), bytes.to_owned()));
            Ok(())
        }

        fn sync(&self, path: &Path) -> std::io::Result<()> {
            self.0.lock().unwrap().push(Step::Sync(path.to_owned()));
            Ok(())
        }

        fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
            self.0
                .lock()
                .unwrap()
                .push(Step::Rename(from.to_owned(), to.to_owned()));
            Ok(())
        }
    }

    #[test]
    fn a_synced_file_reaches_the_disk_before_its_rename_and_the_rename_after() {
        let recorded = Recorded::default();
        replace(&recorded, Path::new("/w/held.json"), b"{}", Keeping::Synced).unwrap();
        assert_eq!(
            recorded.steps(),
            [
                Step::Write("/w/held.json.new".into(), b"{}".to_vec()),
                Step::Sync("/w/held.json.new".into()),
                Step::Rename("/w/held.json.new".into(), "/w/held.json".into()),
                Step::Sync("/w".into()),
            ]
        );
    }

    #[test]
    fn a_file_written_in_a_held_still_window_is_renamed_without_a_sync() {
        let recorded = Recorded::default();
        replace(
            &recorded,
            Path::new("/w/held.json"),
            b"{}",
            Keeping::InHeldStill,
        )
        .unwrap();
        assert_eq!(
            recorded.steps(),
            [
                Step::Write("/w/held.json.new".into(), b"{}".to_vec()),
                Step::Rename("/w/held.json.new".into(), "/w/held.json".into()),
            ]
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
        }
        assert!(replace(&Failing, Path::new("/w/held.json"), b"{}", Keeping::Synced).is_err());
    }

    #[test]
    fn a_synced_file_on_disk_holds_its_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("held.json");
        std::fs::write(&path, b"old").unwrap();
        replace(&Disk, &path, b"{\"m\":{}}", Keeping::Synced).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"m\":{}}");
        assert!(!directory.path().join("held.json.new").exists());
    }
}
