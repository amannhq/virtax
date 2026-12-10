use std::collections::HashMap;
use std::ffi::CString;
use std::ffi::OsStr;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nix::errno::Errno;
use nix::fcntl::OFlag;
use nix::sys::stat::Mode;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::codegen::BoxStream;
use tonic::{Code, Status, Streaming};
use virtax_init_proto::init::{
    AcceptRequest, Chunk, InUse, ListenAnswer, ListenRequest, NoSuchConnection, NothingListens,
    Place, Port, TunnelRequest, place,
};

use crate::machine::Machine;

const CHUNK: usize = 64 * 1024;
const PATIENCE: Duration = Duration::from_secs(10);
const MOST_SOCKET_NAME: usize = 107;
const WAIT: Duration = Duration::from_secs(30);
const SOCKET_MODE: u32 = 0o600;

pub enum Spot {
    Port(SocketAddr),
    Socket(Vec<u8>),
}

impl Spot {
    pub fn parse(place: Option<Place>) -> Result<Self, Status> {
        match place.and_then(|place| place.at) {
            Some(place::At::Port(Port { port, address })) => {
                let port = u16::try_from(port)
                    .ok()
                    .filter(|port| *port != 0)
                    .ok_or_else(|| {
                        Status::invalid_argument("a port is a number from 1 to 65535")
                    })?;
                let address = match address {
                    Some(address) => address.parse::<IpAddr>().map_err(|_| {
                        Status::invalid_argument(format!("{address} is not an IP address"))
                    })?,
                    None => IpAddr::V4(Ipv4Addr::LOCALHOST),
                };
                Ok(Self::Port(SocketAddr::new(address, port)))
            }
            Some(place::At::Socket(path)) if !path.is_empty() && !path.contains('\0') => {
                Ok(Self::Socket(path.into_bytes()))
            }
            Some(place::At::Socket(_)) => Err(Status::invalid_argument("a socket needs a path")),
            None => Err(Status::invalid_argument("say where: a port or a socket")),
        }
    }
}

pub fn nothing_listens() -> Status {
    virtax_guest_program::failure(
        Code::NotFound,
        "nothing listens there inside the machine",
        "virtax.init.NothingListens",
        &NothingListens {},
    )
}

fn unreachable(error: &io::Error) -> Status {
    match Errno::from_raw(error.raw_os_error().unwrap_or(0)) {
        Errno::ECONNREFUSED | Errno::ENOENT | Errno::ENOTDIR | Errno::ECONNRESET => {
            nothing_listens()
        }
        Errno::ENAMETOOLONG => too_long(),
        _ => Status::unavailable(format!("cannot connect there: {error}")),
    }
}

fn too_long() -> Status {
    Status::invalid_argument("the socket's name is longer than a socket can be named")
}

pub struct Socket {
    pub directory: OwnedFd,
    pub name: Vec<u8>,
}

impl Socket {
    fn within<T: Send>(&self, work: impl FnOnce(&Path) -> io::Result<T> + Send) -> io::Result<T> {
        if self.name.len() > MOST_SOCKET_NAME {
            return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
        }
        let name = Path::new(OsStr::from_bytes(&self.name));
        let directory = self.directory.as_raw_fd();
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    // SAFETY: unshare and fchdir take plain numbers; only this thread's working directory changes.
                    let moved = unsafe {
                        libc::unshare(libc::CLONE_FS) == 0 && libc::fchdir(directory) == 0
                    };
                    if !moved {
                        return Err(io::Error::last_os_error());
                    }
                    work(name)
                })
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("the socket's thread failed")))
        })
    }

    fn connect(&self) -> io::Result<UnixStream> {
        let stream = self.within(|name| std::os::unix::net::UnixStream::connect(name))?;
        stream.set_nonblocking(true)?;
        UnixStream::from_std(stream)
    }

    /// Binds the socket with its mode, and gives it to `owner` through a
    /// descriptor of it: nothing here is done to the socket by a name that
    /// could have been swapped for a link meanwhile.
    fn bind(&self, owner: Option<(u32, u32)>) -> io::Result<UnixListener> {
        let listener = self.within(|name| {
            nix::sys::stat::umask(Mode::from_bits_truncate(0o777 & !SOCKET_MODE));
            let listener = std::os::unix::net::UnixListener::bind(name)?;
            let given = match owner {
                Some(owner) => given_to(name, owner),
                None => Ok(()),
            };
            match given {
                Ok(()) => Ok(listener),
                Err(error) => {
                    let _ = std::fs::remove_file(name);
                    Err(error)
                }
            }
        })?;
        listener.set_nonblocking(true)?;
        UnixListener::from_std(listener)
    }
}

/// Gives what is at `name` to `uid` and `gid` when it is a socket, through a
/// descriptor opened without following a link: a link put in its place is
/// neither followed nor given away, and neither is anything but a socket.
fn given_to(name: &Path, (uid, gid): (u32, u32)) -> io::Result<()> {
    let socket = nix::fcntl::open(
        name,
        OFlag::O_PATH | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?;
    let seen = nix::sys::stat::fstat(&socket)?;
    if seen.st_mode & libc::S_IFMT != libc::S_IFSOCK {
        return Err(io::Error::from_raw_os_error(libc::EEXIST));
    }
    // SAFETY: the descriptor is this function's own and the name is an empty C
    // string; AT_EMPTY_PATH makes fchownat act on the descriptor itself.
    let done = unsafe {
        libc::fchownat(
            socket.as_raw_fd(),
            c"".as_ptr(),
            uid,
            gid,
            libc::AT_EMPTY_PATH,
        )
    };
    if done != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn locate(world: Option<i32>, path: &[u8]) -> io::Result<Option<Socket>> {
    let root = world.map_or_else(
        || PathBuf::from("/"),
        |pid| PathBuf::from(format!("/proc/{pid}/root")),
    );
    let root = nix::fcntl::open(
        Path::new(&root),
        OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?;
    let parts: Vec<&[u8]> = path
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty())
        .collect();
    let Some((name, parents)) = parts.split_last() else {
        return Ok(None);
    };
    let mut parent = b"/".to_vec();
    for part in parents {
        parent.extend_from_slice(part);
        parent.push(b'/');
    }
    let parent = CString::new(parent).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let directory =
        crate::files::in_root(&root, parent.as_c_str(), OFlag::O_PATH | OFlag::O_DIRECTORY)?;
    Ok(Some(Socket {
        directory,
        name: name.to_vec(),
    }))
}

pub async fn connect(world: Option<i32>, spot: Spot) -> Result<Connection, Status> {
    match spot {
        Spot::Port(address) => {
            match tokio::time::timeout(PATIENCE, TcpStream::connect(address)).await {
                Ok(Ok(stream)) => Ok(Connection::Tcp(stream)),
                Ok(Err(error)) => Err(unreachable(&error)),
                Err(_) => Err(Status::unavailable(format!(
                    "no answer from {address} within {} seconds",
                    PATIENCE.as_secs()
                ))),
            }
        }
        Spot::Socket(path) => {
            let stream = tokio::task::spawn_blocking(move || {
                locate(world, &path)?
                    .map(|socket| socket.connect())
                    .transpose()
            })
            .await
            .map_err(|error| Status::internal(error.to_string()))?
            .map_err(|error| unreachable(&error))?
            .ok_or_else(nothing_listens)?;
            Ok(Connection::Unix(stream))
        }
    }
}

pub enum Connection {
    Tcp(TcpStream),
    Unix(UnixStream),
}

pub fn carry<R: Send + 'static>(
    connection: Connection,
    first: Option<Chunk>,
    requests: Streaming<R>,
    sent: fn(R) -> Option<Chunk>,
) -> BoxStream<Chunk> {
    match connection {
        Connection::Tcp(stream) => both_ways(stream, first, requests, sent),
        Connection::Unix(stream) => both_ways(stream, first, requests, sent),
    }
}

fn both_ways<C, R>(
    connection: C,
    first: Option<Chunk>,
    mut requests: Streaming<R>,
    sent: fn(R) -> Option<Chunk>,
) -> BoxStream<Chunk>
where
    C: AsyncRead + AsyncWrite + Send + 'static,
    R: Send + 'static,
{
    let (mut reading, mut writing) = tokio::io::split(connection);
    let writer = tokio::spawn(async move {
        if let Some(chunk) = first
            && writing.write_all(&chunk.bytes).await.is_err()
        {
            return;
        }
        loop {
            match requests.message().await {
                Ok(Some(request)) => {
                    if let Some(chunk) = sent(request)
                        && writing.write_all(&chunk.bytes).await.is_err()
                    {
                        return;
                    }
                }
                Ok(None) => {
                    let _ = writing.shutdown().await;
                    std::future::pending::<()>().await;
                }
                Err(_) => return,
            }
        }
    });
    let (send, receive) = mpsc::channel(16);
    tokio::spawn(async move {
        let mut buffer = vec![0; CHUNK];
        loop {
            let read = tokio::select! {
                read = reading.read(&mut buffer) => read,
                () = send.closed() => break,
            };
            match read {
                Ok(0) => break,
                Ok(read) => {
                    let chunk = Chunk {
                        bytes: buffer[..read].to_vec(),
                    };
                    if send.send(Ok(chunk)).await.is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = send
                        .send(Err(Status::unavailable(format!(
                            "the connection broke: {error}"
                        ))))
                        .await;
                    break;
                }
            }
        }
        writer.abort();
    });
    Box::pin(ReceiverStream::new(receive))
}

pub async fn tunnel(
    machine: &Machine,
    mut requests: Streaming<TunnelRequest>,
) -> Result<BoxStream<Chunk>, Status> {
    let first = requests
        .message()
        .await?
        .ok_or_else(|| Status::invalid_argument("a tunnel needs its request"))?;
    let spot = Spot::parse(first.to)?;
    let connection = connect(machine.pid(), spot).await?;
    Ok(carry(connection, first.sent, requests, |request| {
        request.sent
    }))
}

pub struct Waiting {
    next: AtomicU64,
    connections: Mutex<HashMap<String, Connection>>,
}

impl Waiting {
    pub fn new() -> Arc<Self> {
        let start = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        Arc::new(Self {
            next: AtomicU64::new(start << 20),
            connections: Mutex::new(HashMap::new()),
        })
    }

    fn connections(&self) -> std::sync::MutexGuard<'_, HashMap<String, Connection>> {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn keep(self: &Arc<Self>, connection: Connection) -> String {
        let id = format!("{:x}", self.next.fetch_add(1, Ordering::Relaxed));
        self.connections().insert(id.clone(), connection);
        let waiting = Arc::clone(self);
        let forgotten = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(WAIT).await;
            waiting.connections().remove(&forgotten);
        });
        id
    }

    fn take(&self, id: &str) -> Option<Connection> {
        self.connections().remove(id)
    }
}

fn in_use() -> Status {
    virtax_guest_program::failure(
        Code::FailedPrecondition,
        "something inside the machine listens there already",
        "virtax.init.InUse",
        &InUse {},
    )
}

fn unbindable(error: &io::Error) -> Status {
    match Errno::from_raw(error.raw_os_error().unwrap_or(0)) {
        Errno::EADDRINUSE | Errno::EEXIST => in_use(),
        Errno::ENAMETOOLONG => too_long(),
        Errno::EADDRNOTAVAIL => {
            Status::invalid_argument(format!("the machine has no such address: {error}"))
        }
        Errno::ENOENT | Errno::ENOTDIR => Status::invalid_argument(format!(
            "the socket's directory does not exist inside the machine: {error}"
        )),
        _ => Status::internal(format!("cannot listen there: {error}")),
    }
}

enum Listener {
    Tcp(TcpListener),
    Unix {
        listener: UnixListener,
        socket: Socket,
        /// The directory made for the socket, in the directory that holds it.
        made: Option<Socket>,
    },
}

impl Listener {
    async fn accept(&self) -> io::Result<(Connection, Option<String>)> {
        match self {
            Self::Tcp(listener) => listener
                .accept()
                .await
                .map(|(stream, from)| (Connection::Tcp(stream), Some(from.to_string()))),
            Self::Unix { listener, .. } => listener
                .accept()
                .await
                .map(|(stream, _)| (Connection::Unix(stream), None)),
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Self::Unix { socket, made, .. } = self {
            let _ = nix::unistd::unlinkat(
                &socket.directory,
                socket.name.as_slice(),
                nix::unistd::UnlinkatFlags::NoRemoveDir,
            );
            if let Some(made) = made {
                let _ = nix::unistd::unlinkat(
                    &made.directory,
                    made.name.as_slice(),
                    nix::unistd::UnlinkatFlags::RemoveDir,
                );
            }
        }
    }
}

async fn bind(
    world: Option<i32>,
    owner: Option<(u32, u32)>,
    spot: Spot,
) -> Result<Listener, Status> {
    match spot {
        Spot::Port(address) => TcpListener::bind(address)
            .await
            .map(Listener::Tcp)
            .map_err(|error| unbindable(&error)),
        Spot::Socket(path) => {
            let (listener, socket) = tokio::task::spawn_blocking(move || {
                locate(world, &path)?
                    .map(|socket| socket.bind(owner).map(|listener| (listener, socket)))
                    .transpose()
            })
            .await
            .map_err(|error| Status::internal(error.to_string()))?
            .map_err(|error| unbindable(&error))?
            .ok_or_else(|| Status::invalid_argument("a socket needs a name"))?;
            Ok(Listener::Unix {
                listener,
                socket,
                made: None,
            })
        }
    }
}

/// A socket at `path` that is `owner`'s alone: the directory that holds it is
/// made anew, is the owner's and lets nobody else in, and is refused when
/// anything is at its path already; the socket in it is the owner's too.
async fn bind_alone(
    world: Option<i32>,
    owner: (u32, u32),
    path: Vec<u8>,
) -> Result<Listener, Status> {
    let Some((directory, name)) = path
        .iter()
        .rposition(|byte| *byte == b'/')
        .map(|at| (path[..at].to_vec(), path[at + 1..].to_vec()))
        .filter(|(directory, name)| !directory.is_empty() && !name.is_empty())
    else {
        return Err(Status::invalid_argument(
            "a socket for a user is named inside a directory made for it",
        ));
    };
    tokio::task::spawn_blocking(move || {
        let made =
            locate(world, &directory)?.ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))?;
        let own = made_closed(&made)?;
        let socket = Socket {
            directory: own,
            name,
        };
        let given = socket.bind(Some(owner)).and_then(|listener| {
            handed_over(&socket.directory, owner)?;
            Ok(listener)
        });
        match given {
            Ok(listener) => Ok(Listener::Unix {
                listener,
                socket,
                made: Some(made),
            }),
            Err(error) => {
                let _ = nix::unistd::unlinkat(
                    &socket.directory,
                    socket.name.as_slice(),
                    nix::unistd::UnlinkatFlags::NoRemoveDir,
                );
                let _ = nix::unistd::unlinkat(
                    &made.directory,
                    made.name.as_slice(),
                    nix::unistd::UnlinkatFlags::RemoveDir,
                );
                Err(error)
            }
        }
    })
    .await
    .map_err(|error| Status::internal(error.to_string()))?
    .map_err(|error| unbindable(&error))
}

/// Makes the directory `made` names, failing when anything is there already,
/// and opens it without following a link. What is opened must be this
/// program's own, empty and closed to everyone else, the directory just made:
/// a directory someone else put there meanwhile is refused and left as it is.
/// It stays this program's alone until [`handed_over`].
fn made_closed(made: &Socket) -> io::Result<OwnedFd> {
    let name = made.name.as_slice();
    nix::sys::stat::mkdirat(&made.directory, name, Mode::S_IRWXU)?;
    let directory = nix::fcntl::openat(
        &made.directory,
        name,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?;
    let seen = nix::sys::stat::fstat(&directory)?;
    let ours = seen.st_mode & libc::S_IFMT == libc::S_IFDIR
        && seen.st_uid == nix::unistd::geteuid().as_raw()
        && seen.st_nlink == 2
        && seen.st_mode & 0o077 == 0;
    if !ours {
        return Err(io::Error::from_raw_os_error(libc::EEXIST));
    }
    Ok(directory)
}

/// Gives the directory to `owner` alone, by its descriptor, once everything in
/// it is as it will stay.
fn handed_over(directory: &OwnedFd, (uid, gid): (u32, u32)) -> io::Result<()> {
    nix::sys::stat::fchmod(directory, Mode::S_IRWXU)?;
    nix::unistd::fchown(
        directory,
        Some(nix::unistd::Uid::from_raw(uid)),
        Some(nix::unistd::Gid::from_raw(gid)),
    )?;
    Ok(())
}

pub async fn listen(
    machine: &Machine,
    request: ListenRequest,
) -> Result<BoxStream<ListenAnswer>, Status> {
    let spot = Spot::parse(request.at)?;
    let listener = match (request.r#for, spot) {
        (None, spot) => bind(machine.pid(), machine.owner(), spot).await?,
        (Some(user), Spot::Socket(path)) => {
            let user = crate::users::find(Path::new("/"), Some(&user))
                .map_err(crate::exec::no_such_user)?;
            bind_alone(machine.pid(), (user.identity.uid, user.identity.gid), path).await?
        }
        (Some(_), Spot::Port(_)) => {
            return Err(Status::invalid_argument("only a socket is for a user"));
        }
    };
    let waiting = machine.waiting();
    let (send, receive) = mpsc::channel(16);
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                accepted = listener.accept() => accepted,
                () = send.closed() => break,
            };
            match accepted {
                Ok((connection, from)) => {
                    let connection = waiting.keep(connection);
                    if send
                        .send(Ok(ListenAnswer { connection, from }))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(error) => tracing::warn!(%error, "cannot take a connection"),
            }
        }
        drop(listener);
    });
    Ok(Box::pin(ReceiverStream::new(receive)))
}

pub async fn accept(
    machine: &Machine,
    mut requests: Streaming<AcceptRequest>,
) -> Result<BoxStream<Chunk>, Status> {
    let first = requests
        .message()
        .await?
        .ok_or_else(|| Status::invalid_argument("an accept needs its request"))?;
    let connection = machine.waiting().take(&first.connection).ok_or_else(|| {
        virtax_guest_program::failure(
            Code::NotFound,
            "no such connection waits to be taken",
            "virtax.init.NoSuchConnection",
            &NoSuchConnection {
                connection: first.connection.clone(),
            },
        )
    })?;
    Ok(carry(connection, first.sent, requests, |request| {
        request.sent
    }))
}
