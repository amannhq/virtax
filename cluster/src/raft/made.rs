//! A fjall database is made whole beside its place and only then put there,
//! so that a node stopped at any instant of the making finds at its place
//! either nothing or a whole database. fjall makes a database in several
//! steps and refuses for good one it was stopped in the middle of.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// The file fjall 3 writes, and syncs, last when it makes a database, before
/// its open returns: a directory without it never acknowledged a write.
const MADE: &str = "version";

/// Makes sure a whole database is at `at`: when none is, `make` makes one in
/// a directory beside it, which is synced and renamed into place. A directory
/// at `at` that fjall never finished making is removed first.
pub(crate) fn whole(at: &Path, make: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    if at.join(MADE).try_exists()? {
        return Ok(());
    }
    let (parent, making) = beside(at)?;
    fs::create_dir_all(&parent)?;
    if at.try_exists()? {
        tracing::warn!(
            at = %at.display(),
            "a database that fjall never finished making is removed and made again: it never acknowledged a write"
        );
        fs::remove_dir_all(at)?;
    }
    if making.try_exists()? {
        fs::remove_dir_all(&making)?;
    }
    make(&making)?;
    synced(&making)?;
    fs::rename(&making, at)?;
    File::open(&parent)?.sync_all()
}

fn beside(at: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let name = at
        .file_name()
        .ok_or_else(|| io::Error::other(format!("{} names no directory", at.display())))?;
    let parent = at
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let mut making = name.to_owned();
    making.push(".making");
    let making = parent.join(making);
    Ok((parent, making))
}

/// Syncs every file and directory under `at`, `at` itself last.
fn synced(at: &Path) -> io::Result<()> {
    for entry in fs::read_dir(at)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            synced(&path)?;
        } else {
            File::open(&path)?.sync_all()?;
        }
    }
    File::open(at)?.sync_all()
}

#[cfg(test)]
mod tests;
