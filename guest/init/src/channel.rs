use std::io;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};

use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

pub struct Borrowed(pub RawFd);

impl AsRawFd for Borrowed {
    fn as_raw_fd(&self) -> RawFd {
        self.0
    }
}

pub fn watch(fd: RawFd) -> io::Result<AsyncFd<Borrowed>> {
    // SAFETY: the descriptors watched this way are the root's, which stay open while the library runs.
    unsafe { AsyncFd::register(Borrowed(fd)) }.map_err(io::Error::from)
}

pub fn nonblocking(fd: RawFd) -> io::Result<()> {
    // SAFETY: F_GETFL and F_SETFL only read and set the status flags of an open descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    // SAFETY: as above.
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn incoming(listener: RawFd) -> io::Result<ReceiverStream<io::Result<UnixStream>>> {
    nonblocking(listener)?;
    let listener = watch(listener)?;
    let (send, receive) = mpsc::channel(16);
    tokio::spawn(async move {
        loop {
            let mut ready = match listener.readable().await {
                Ok(ready) => ready,
                Err(error) => {
                    tracing::error!(%error, "cannot wait for connections");
                    return;
                }
            };
            // SAFETY: accept4 on the open listening socket, with no address wanted.
            let accepted = unsafe {
                libc::accept4(
                    listener.get_ref().0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                )
            };
            if accepted < 0 {
                let error = io::Error::last_os_error();
                match error.kind() {
                    io::ErrorKind::WouldBlock => ready.clear_ready(),
                    _ => tracing::warn!(%error, "cannot accept a connection"),
                }
                continue;
            }
            // SAFETY: accept4 returned a new connected stream socket that nothing else owns.
            let stream = unsafe { std::os::unix::net::UnixStream::from_raw_fd(accepted) };
            if send.send(UnixStream::from_std(stream)).await.is_err() {
                return;
            }
        }
    });
    Ok(ReceiverStream::new(receive))
}

pub fn own<T: AsRawFd>(owned: T) -> io::Result<AsyncFd<T>> {
    nonblocking(owned.as_raw_fd())?;
    // SAFETY: `owned` owns its descriptor, which stays open for as long as the `AsyncFd` holds it.
    unsafe { AsyncFd::register(owned) }.map_err(io::Error::from)
}

pub async fn read<T: AsRawFd>(from: &AsyncFd<T>, buffer: &mut [u8]) -> io::Result<usize> {
    from.async_io(Interest::READABLE, |inner| {
        // SAFETY: reading into a buffer that lives across the call.
        let read =
            unsafe { libc::read(inner.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
        match usize::try_from(read) {
            Ok(read) => Ok(read),
            Err(_) => match io::Error::last_os_error() {
                error if error.raw_os_error() == Some(libc::EIO) => Ok(0),
                error => Err(error),
            },
        }
    })
    .await
}

pub async fn read_exact<T: AsRawFd>(from: &AsyncFd<T>, buffer: &mut [u8]) -> io::Result<()> {
    let mut got = 0;
    while let Some(rest) = buffer.get_mut(got..).filter(|rest| !rest.is_empty()) {
        match read(from, rest).await? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            read => got += read,
        }
    }
    Ok(())
}

pub async fn write_all<T: AsRawFd>(to: &AsyncFd<T>, bytes: &[u8]) -> io::Result<()> {
    let mut sent = 0;
    while let Some(rest) = bytes.get(sent..).filter(|rest| !rest.is_empty()) {
        sent += to
            .async_io(Interest::WRITABLE, |inner| {
                // SAFETY: writing from a buffer that lives across the call.
                let written =
                    unsafe { libc::write(inner.as_raw_fd(), rest.as_ptr().cast(), rest.len()) };
                usize::try_from(written).map_err(|_| io::Error::last_os_error())
            })
            .await?;
    }
    Ok(())
}
