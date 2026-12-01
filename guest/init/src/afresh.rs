use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const BLKFLSBUF: libc::c_ulong = 0x1261;

fn device(of: &Path) -> io::Result<String> {
    let mounted = std::fs::metadata(of)?.dev();
    let (major, minor) = (libc::major(mounted), libc::minor(mounted));
    let uevent = std::fs::read_to_string(format!("/sys/dev/block/{major}:{minor}/uevent"))?;
    uevent
        .lines()
        .find_map(|line| line.strip_prefix("DEVNAME="))
        .map(|name| format!("/dev/{name}"))
        .ok_or_else(|| io::Error::other("the assets' device has no name"))
}

fn flush(device: &str) -> io::Result<()> {
    let opened = std::fs::File::open(device)?;
    // SAFETY: BLKFLSBUF takes no argument beyond the open block device.
    match unsafe { libc::ioctl(opened.as_raw_fd(), BLKFLSBUF, 0) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn drop_caches(which: &[u8]) {
    if let Err(error) = std::fs::write("/proc/sys/vm/drop_caches", which) {
        tracing::warn!(%error, "cannot have the kernel forget what it read");
    }
}

fn forget_pages(directory: &Path) -> io::Result<()> {
    let opened = std::fs::File::open(directory)?;
    // SAFETY: posix_fadvise takes an open descriptor and plain numbers.
    match unsafe { libc::posix_fadvise(opened.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) } {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error)),
    }
}

pub fn look_again(directory: &Path, found: impl Fn() -> bool) -> bool {
    if let Err(error) = forget_pages(directory) {
        tracing::warn!(%error, "cannot drop what the kernel read of the directory");
    }
    match device(directory).and_then(|device| flush(&device)) {
        Ok(()) => {}
        Err(error) => tracing::warn!(%error, "cannot drop what the kernel read of the assets"),
    }
    drop_caches(b"2");
    if found() {
        tracing::info!(
            "the assets were read afresh: the directory, their device and the kernel's names"
        );
        return true;
    }
    drop_caches(b"3");
    let now = found();
    tracing::info!(
        found = now,
        "the assets were read afresh: every clean page of the machine"
    );
    now
}
