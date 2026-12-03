use std::fs::OpenOptions;
use std::os::fd::AsRawFd;
use std::path::Path;

use anyhow::{Context, bail};
use virtax_cluster::configuration::PutAway;
use virtax_host_module::Control;
use virtax_machine::{Bytes, HostFile};

const GIB: u64 = 1 << 30;

pub fn reserve(memory: u64) -> u64 {
    (2 * GIB).max(memory / 16)
}

pub fn keep(put_away: &PutAway, memory: u64) -> u64 {
    put_away
        .keep
        .map_or_else(|| memory.saturating_sub(reserve(memory)), |keep| keep.0)
}

/// How the file to put memory away in was found at a start with nothing put
/// away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prepared {
    /// A file of the size asked for was at the path, and is kept as it is,
    /// written already.
    Kept,
    /// The file was made anew, its room taken and every byte of it written
    /// once, in `took`.
    Made { took: std::time::Duration },
}

/// Makes the file to put memory away in ready: kept when one of `size` bytes
/// is at `file` already, else made anew and written once with zeros. A file
/// whose room is only taken (fallocate) has extents not written yet, and on
/// xfs every write into such a range converts it, a journal transaction at
/// each write's end, which slows putting memory away a lot.
pub fn prepared(file: &Path, size: u64) -> anyhow::Result<Prepared> {
    if std::fs::metadata(file).is_ok_and(|found| found.is_file() && found.len() == size) {
        return Ok(Prepared::Kept);
    }
    let started = std::time::Instant::now();
    made(file, size)?;
    written(file, size)?;
    Ok(Prepared::Made {
        took: started.elapsed(),
    })
}

fn made(file: &Path, size: u64) -> anyhow::Result<()> {
    if let Some(directory) = file.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let made = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(file)
        .with_context(|| format!("the file to put memory away in, {}", file.display()))?;
    let length = i64::try_from(size).context("the file to put memory away in is too large")?;
    // SAFETY: posix_fallocate takes an open descriptor and a range, and touches nothing else.
    let failed = unsafe { libc::posix_fallocate(made.as_raw_fd(), 0, length) };
    if failed != 0 {
        bail!(
            "room for {} cannot be kept in {}: {}",
            size,
            file.display(),
            std::io::Error::from_raw_os_error(failed)
        );
    }
    Ok(())
}

/// How much is written at once when a file to put memory away in is written.
const WRITTEN_AT_ONCE: usize = 8 << 20;

/// A page-aligned run of zeros, as direct writes need.
#[repr(C, align(4096))]
#[derive(Clone, Copy)]
struct Page([u8; 4096]);

/// Writes every byte of `file`, `size` long, once with zeros, past the page
/// cache where the file system allows it, so as not to crowd out machines'
/// memory, saying how far it is every 10 seconds.
fn written(file: &Path, size: u64) -> anyhow::Result<()> {
    use std::os::unix::fs::{FileExt, OpenOptionsExt};
    let direct = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_DIRECT)
        .open(file);
    let writing = match direct {
        Ok(opened) => opened,
        Err(_) => OpenOptions::new()
            .write(true)
            .open(file)
            .with_context(|| format!("the file to put memory away in, {}", file.display()))?,
    };
    let pages = vec![Page([0; 4096]); WRITTEN_AT_ONCE / 4096];
    // SAFETY: the pages are plain bytes laid out one after the other, live through every use of the slice, and never written through it.
    let zeros: &[u8] =
        unsafe { std::slice::from_raw_parts(pages.as_ptr().cast::<u8>(), WRITTEN_AT_ONCE) };
    let whole = size - size % 4096;
    let started = std::time::Instant::now();
    let mut told = started;
    let mut at = 0;
    while at < whole {
        let length = usize::try_from((whole - at).min(WRITTEN_AT_ONCE as u64))?;
        writing
            .write_all_at(&zeros[..length], at)
            .with_context(|| format!("{} cannot be written at {at}", file.display()))?;
        at += length as u64;
        if told.elapsed() >= std::time::Duration::from_secs(10) {
            told = std::time::Instant::now();
            tracing::info!(file = %file.display(), written = at, size, took_s = started.elapsed().as_secs(), "the file to put memory away in is being written once");
        }
    }
    if whole < size {
        let tail = OpenOptions::new().write(true).open(file)?;
        let length = usize::try_from(size - whole)?;
        tail.write_all_at(&zeros[..length], whole)?;
        tail.sync_data()?;
    }
    writing
        .sync_data()
        .with_context(|| format!("{} cannot be synced", file.display()))?;
    Ok(())
}

/// The oldest ABI of the host module a worker that puts memory away runs
/// on: one whose writes make room themselves and say when the file is full.
pub const PUT_AWAY_ABI: u32 = 2;

/// Refuses a worker told to put memory away with no host module loaded, or
/// on one whose ABI is older than [`PUT_AWAY_ABI`], naming where it read the
/// module's ABI and both numbers.
pub fn refuse_an_older_module(abi: Option<u32>) -> anyhow::Result<()> {
    let Some(abi) = abi else {
        anyhow::bail!(
            "[own] put_away is set and no host module is loaded: putting memory away needs the host module, of ABI {PUT_AWAY_ABI} or later"
        );
    };
    anyhow::ensure!(
        abi >= PUT_AWAY_ABI,
        "[own] put_away is set and the loaded host module speaks ABI {abi} ({}, 1 when it says nothing): putting memory away needs ABI {PUT_AWAY_ABI} or later",
        virtax_host_module::ABI_PARAMETER
    );
    Ok(())
}

pub fn settle(put_away: &PutAway, memory: u64) -> anyhow::Result<()> {
    refuse_an_older_module(
        virtax_host_module::module_abi().context("the host module's ABI does not read")?,
    )?;
    let control = Control::open().context("the host module's control device does not open")?;
    let held = control
        .held()
        .context("the host module does not say what it holds")?;
    match held.put_away.0 + held.room.0 {
        0 => match prepared(&put_away.file, put_away.size.0)? {
            Prepared::Kept => tracing::info!(
                file = %put_away.file.display(),
                size = put_away.size.0,
                "the file to put memory away in is kept as it was: a file of its size is at its path, written already"
            ),
            Prepared::Made { took } => tracing::info!(
                file = %put_away.file.display(),
                size = put_away.size.0,
                took_s = took.as_secs(),
                "the file to put memory away in is made and written once with zeros"
            ),
        },
        _ => tracing::info!(
            file = %put_away.file.display(),
            put_away = held.put_away.0,
            "the host module puts memory away already; its file is left as it is"
        ),
    }
    let keep = keep(put_away, memory);
    let keeping = control
        .put_away(
            Some(&HostFile::from(put_away.file.clone())),
            Some(Bytes(keep)),
        )
        .map_err(|error| anyhow::anyhow!("the host module does not put memory away: {error}"))?;
    tracing::info!(
        file = %put_away.file.display(),
        keep,
        room = keeping.room.0,
        "machines' memory beyond what they may hold is put away"
    );
    Ok(())
}

/// A worker whose configuration puts no memory away turns the host module's
/// putting away off, if a configuration before had it on and nothing is put
/// away; with pages put away still, it says so and leaves the module as it
/// is, as those pages come back only as their machines touch them or end.
pub fn stop_if_unused() {
    let Ok(control) = Control::open() else {
        return;
    };
    let Ok(held) = control.held() else {
        return;
    };
    if held.put_away.0 + held.room.0 == 0 {
        return;
    }
    if held.put_away.0 != 0 {
        tracing::warn!(
            put_away = held.put_away.0,
            "this worker's configuration puts no memory away, and the host module still holds pages put away: it goes on putting memory away until they are all back, and is turned off at a start after that"
        );
        return;
    }
    match control.put_away(None, None) {
        Ok(_) => tracing::info!(
            "this worker's configuration puts no memory away: the host module no longer does"
        ),
        Err(error) => tracing::warn!(
            "this worker's configuration puts no memory away, and the host module goes on: {error}"
        ),
    }
}

pub fn held() -> Option<(u64, u64)> {
    let held = Control::open().and_then(|control| control.held()).ok()?;
    Some((held.put_away.0, held.room.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use virtax_cluster::configuration::Size;

    #[test]
    fn a_worker_keeps_two_gib_or_a_sixteenth_of_its_memory_for_itself_unless_told_how_much_machines_may_hold()
     {
        let put_away = |keep| PutAway {
            file: "/var/lib/virtax/put-away".into(),
            size: Size(64 * GIB),
            keep,
        };
        assert_eq!(keep(&put_away(None), 16 * GIB), 14 * GIB);
        assert_eq!(keep(&put_away(None), 512 * GIB), 480 * GIB);
        assert_eq!(keep(&put_away(Some(Size(100 * GIB))), 512 * GIB), 100 * GIB);
    }

    #[test]
    fn a_worker_s_own_configuration_says_where_and_how_much_memory_is_put_away() {
        let put_away = |line: &str| -> Result<Option<PutAway>, toml::de::Error> {
            let configuration: virtax_cluster::Configuration = toml::from_str(&format!(
                r#"
                [common]
                controls = [{{ name = "ctl-0", at = "127.0.0.1" }}]
                kek = "a test kek"
                node_key = "a test node key"

                [own]
                name = "worker-0"
                at = "127.0.0.1"
                {line}
                "#
            ))?;
            Ok(configuration.own.put_away)
        };
        assert_eq!(put_away("").unwrap(), None);
        assert_eq!(
            put_away(r#"put_away = { file = "/var/lib/virtax/away", size = "64G" }"#).unwrap(),
            Some(PutAway {
                file: "/var/lib/virtax/away".into(),
                size: Size(64 * GIB),
                keep: None,
            })
        );
        assert_eq!(
            put_away(r#"put_away = { file = "/away", size = 1073741824, keep = "512MiB" }"#)
                .unwrap()
                .map(|put_away| (put_away.size, put_away.keep)),
            Some((Size(GIB), Some(Size(512 << 20))))
        );
        assert!(put_away(r#"put_away = { file = "/away", size = "lots" }"#).is_err());
        assert!(put_away(r#"put_away = { file = "/away" }"#).is_err());
    }
}

#[cfg(test)]
mod abi_tests {
    use super::*;

    #[test]
    fn a_worker_puts_memory_away_only_on_a_module_of_abi_2_or_later() {
        let refused = refuse_an_older_module(None).expect_err("no module is refused");
        assert!(
            refused.to_string().contains("no host module is loaded"),
            "{refused}"
        );
        let refused = refuse_an_older_module(Some(1)).expect_err("version 1 is refused");
        let said = refused.to_string();
        assert!(
            said.contains(virtax_host_module::ABI_PARAMETER)
                && said.contains("ABI 1")
                && said.contains("ABI 2"),
            "{said}"
        );
        refuse_an_older_module(Some(2)).expect("version 2");
        refuse_an_older_module(Some(3)).expect("a later version");
    }

    #[test]
    fn a_file_of_its_size_is_kept_as_it_is_and_another_is_made_anew_and_written_once() {
        let directory = tempfile::tempdir().expect("a directory");
        let file = directory.path().join("away/memory");
        let size = 3 * (1 << 20) + 3 * 4096 + 100;
        assert!(matches!(
            prepared(&file, size).expect("made"),
            Prepared::Made { .. }
        ));
        let made = std::fs::read(&file).expect("read");
        assert_eq!(made.len() as u64, size);
        assert!(made.iter().all(|byte| *byte == 0), "written with zeros");

        let mut marked = made;
        marked[4096] = 7;
        std::fs::write(&file, &marked).expect("a mark");
        assert_eq!(prepared(&file, size).expect("kept"), Prepared::Kept);
        assert_eq!(
            std::fs::read(&file).expect("read")[4096],
            7,
            "a file of its size is kept as it is"
        );

        assert!(matches!(
            prepared(&file, size + 4096).expect("made anew"),
            Prepared::Made { .. }
        ));
        let anew = std::fs::read(&file).expect("read");
        assert_eq!(anew.len() as u64, size + 4096);
        assert!(
            anew.iter().all(|byte| *byte == 0),
            "a file of another size is made anew"
        );
    }
}
