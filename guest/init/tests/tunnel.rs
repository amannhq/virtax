mod common;

use common::{assets, start};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::Code;
use tonic::transport::Channel;
use virtax_init_proto::init::init_client::InitClient;
use virtax_init_proto::init::{
    AcceptRequest, Chunk, InUse, ListenRequest, NoSuchConnection, NothingListens, Place, Port,
    TunnelRequest, place,
};

fn to_port(port: u16) -> Place {
    Place {
        at: Some(place::At::Port(Port {
            port: u32::from(port),
            address: None,
        })),
    }
}

fn to_socket(path: &std::path::Path) -> Place {
    Place {
        at: Some(place::At::Socket(
            path.to_str().expect("a path in UTF-8").to_owned(),
        )),
    }
}

fn sent(bytes: &[u8]) -> TunnelRequest {
    TunnelRequest {
        to: None,
        sent: Some(Chunk {
            bytes: bytes.to_vec(),
        }),
    }
}

async fn tunnel(channel: Channel, to: Place, then: &[&[u8]]) -> Result<Vec<u8>, tonic::Status> {
    let (send, receive) = mpsc::channel(16);
    send.send(TunnelRequest {
        to: Some(to),
        sent: None,
    })
    .await
    .expect("the tunnel takes its request");
    for bytes in then {
        send.send(sent(bytes))
            .await
            .expect("the tunnel takes bytes");
    }
    drop(send);
    let mut answers = InitClient::new(channel)
        .tunnel(ReceiverStream::new(receive))
        .await?
        .into_inner();
    let mut came = Vec::new();
    while let Some(chunk) = answers.message().await? {
        came.extend_from_slice(&chunk.bytes);
    }
    Ok(came)
}

async fn shout<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(mut stream: S) {
    let mut heard = Vec::new();
    stream
        .read_to_end(&mut heard)
        .await
        .expect("the peer reads until the tunnel's end");
    stream
        .write_all(&heard.to_ascii_uppercase())
        .await
        .expect("the peer answers");
}

#[tokio::test]
async fn a_tunnel_to_a_port_carries_bytes_both_ways_and_ends_when_the_peer_closes() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port to listen on");
    let port = listener.local_addr().expect("a bound port").port();
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("a connection");
        shout(stream).await;
    });
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let came = tunnel(channel, to_port(port), &[b"hello ", b"there"])
        .await
        .expect("the tunnel works");
    assert_eq!(came, b"HELLO THERE");
    peer.await.expect("the peer ends");
    drop(running);
}

#[tokio::test]
async fn a_tunnel_to_a_socket_at_a_path_carries_bytes_both_ways() {
    let directory = tempfile::tempdir().expect("a directory for the socket");
    let path = directory.path().join("peer.sock");
    let listener = tokio::net::UnixListener::bind(&path).expect("a socket to listen on");
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("a connection");
        shout(stream).await;
    });
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let came = tunnel(channel, to_socket(&path), &[b"quiet"])
        .await
        .expect("the tunnel works");
    assert_eq!(came, b"QUIET");
    peer.await.expect("the peer ends");
    drop(running);
}

fn nothing_listens(status: &tonic::Status) {
    assert_eq!(status.code(), Code::NotFound, "{status:?}");
    let detail: NothingListens =
        virtax_program::failure_detail(status, "virtax.init.NothingListens")
            .expect("the failure names NothingListens");
    assert_eq!(detail, NothingListens {});
}

#[tokio::test]
async fn a_tunnel_to_where_nothing_listens_is_nothing_listens() {
    let free = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("a port")
        .local_addr()
        .expect("a bound port")
        .port();
    let directory = tempfile::tempdir().expect("a directory without a socket");
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let refused = tunnel(channel.clone(), to_port(free), &[])
        .await
        .expect_err("nothing listens on a free port");
    nothing_listens(&refused);
    let missing = tunnel(
        channel.clone(),
        to_socket(&directory.path().join("none.sock")),
        &[],
    )
    .await
    .expect_err("nothing listens at a missing path");
    nothing_listens(&missing);
    let file = directory.path().join("plain");
    std::fs::write(&file, b"not a socket").expect("a plain file");
    let plain = tunnel(channel, to_socket(&file), &[])
        .await
        .expect_err("nothing listens at a plain file");
    nothing_listens(&plain);
    drop(running);
}

async fn accept(
    channel: Channel,
    connection: String,
    then: &[&[u8]],
) -> Result<Vec<u8>, tonic::Status> {
    let (send, receive) = mpsc::channel(16);
    send.send(AcceptRequest {
        connection,
        sent: None,
    })
    .await
    .expect("the accept takes its request");
    for bytes in then {
        send.send(AcceptRequest {
            connection: String::new(),
            sent: Some(Chunk {
                bytes: bytes.to_vec(),
            }),
        })
        .await
        .expect("the accept takes bytes");
    }
    drop(send);
    let mut answers = InitClient::new(channel)
        .accept(ReceiverStream::new(receive))
        .await?
        .into_inner();
    let mut came = Vec::new();
    while let Some(chunk) = answers.message().await? {
        came.extend_from_slice(&chunk.bytes);
    }
    Ok(came)
}

async fn answer<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(mut stream: S) -> Vec<u8> {
    stream
        .write_all(b"from inside")
        .await
        .expect("the client writes");
    stream.shutdown().await.expect("the client ends its half");
    let mut heard = Vec::new();
    stream
        .read_to_end(&mut heard)
        .await
        .expect("the client reads");
    heard
}

#[tokio::test]
async fn a_listen_on_a_port_says_each_connection_and_accept_carries_it_both_ways() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("a port")
        .local_addr()
        .expect("a bound port")
        .port();
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let mut said = InitClient::new(channel.clone())
        .listen(ListenRequest {
            at: Some(to_port(port)),
            ..Default::default()
        })
        .await
        .expect("the listen works")
        .into_inner();
    let client = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("the listen takes connections");
    let from = client.local_addr().expect("a local address").to_string();
    let client = tokio::spawn(answer(client));
    let arrived = said
        .message()
        .await
        .expect("the listen says connections")
        .expect("a connection");
    assert_eq!(arrived.from.as_deref(), Some(from.as_str()));
    let came = accept(
        channel.clone(),
        arrived.connection.clone(),
        &[b"from ", b"outside"],
    )
    .await
    .expect("the accept works");
    assert_eq!(came, b"from inside");
    assert_eq!(client.await.expect("the client ends"), b"from outside");
    let again = accept(channel, arrived.connection.clone(), &[])
        .await
        .expect_err("a connection is accepted once");
    assert_eq!(again.code(), Code::NotFound);
    let detail: NoSuchConnection =
        virtax_program::failure_detail(&again, "virtax.init.NoSuchConnection")
            .expect("the failure names NoSuchConnection");
    assert_eq!(detail.connection, arrived.connection);
    drop(running);
}

#[tokio::test]
async fn a_listen_on_a_socket_takes_connections_and_removes_the_socket_when_it_ends() {
    let directory = tempfile::tempdir().expect("a directory for the socket");
    let path = directory.path().join("inside.sock");
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let mut said = InitClient::new(channel.clone())
        .listen(ListenRequest {
            at: Some(to_socket(&path)),
            ..Default::default()
        })
        .await
        .expect("the listen works")
        .into_inner();
    let client = tokio::net::UnixStream::connect(&path)
        .await
        .expect("the socket takes connections");
    let client = tokio::spawn(answer(client));
    let arrived = said
        .message()
        .await
        .expect("the listen says connections")
        .expect("a connection");
    assert_eq!(arrived.from, None);
    let came = accept(channel.clone(), arrived.connection, &[b"hi"])
        .await
        .expect("the accept works");
    assert_eq!(came, b"from inside");
    assert_eq!(client.await.expect("the client ends"), b"hi");
    drop(said);
    for _ in 0..100 {
        if !path.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(!path.exists(), "the socket is gone once the listen ends");
    drop(running);
}

#[tokio::test]
async fn a_listen_where_something_listens_is_in_use() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = taken.local_addr().expect("a bound port").port();
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let refused = InitClient::new(channel)
        .listen(ListenRequest {
            at: Some(to_port(port)),
            ..Default::default()
        })
        .await
        .expect_err("the port is taken");
    assert_eq!(refused.code(), Code::FailedPrecondition, "{refused:?}");
    let detail: InUse = virtax_program::failure_detail(&refused, "virtax.init.InUse")
        .expect("the failure names InUse");
    assert_eq!(detail, InUse {});
    drop(running);
}

fn listen_for(path: &std::path::Path, user: &str) -> ListenRequest {
    ListenRequest {
        at: Some(to_socket(path)),
        r#for: Some(user.to_owned()),
    }
}

fn in_use(status: &tonic::Status) {
    assert_eq!(status.code(), Code::FailedPrecondition, "{status:?}");
    let detail: InUse = virtax_program::failure_detail(status, "virtax.init.InUse")
        .expect("the failure names InUse");
    assert_eq!(detail, InUse {});
}

async fn gone(path: &std::path::Path) -> bool {
    for _ in 0..100 {
        if std::fs::symlink_metadata(path).is_err() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    false
}

fn me() -> (u32, u32) {
    let this = std::fs::metadata("/proc/self").expect("this process");
    (
        std::os::unix::fs::MetadataExt::uid(&this),
        std::os::unix::fs::MetadataExt::gid(&this),
    )
}

#[tokio::test]
async fn a_socket_for_a_user_is_in_a_directory_made_for_it_that_is_theirs_alone_and_goes_with_it() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let tmp = tempfile::tempdir().expect("a directory like /tmp");
    let own = tmp.path().join("ssh-a1b2c3");
    let path = own.join("agent.sock");
    let (uid, gid) = me();
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let mut said = InitClient::new(channel.clone())
        .listen(listen_for(&path, &uid.to_string()))
        .await
        .expect("the listen works")
        .into_inner();
    let directory = std::fs::symlink_metadata(&own).expect("the directory is made");
    assert!(directory.is_dir());
    assert_eq!(directory.permissions().mode() & 0o7777, 0o700);
    assert_eq!((directory.uid(), directory.gid()), (uid, gid));
    let socket = std::fs::symlink_metadata(&path).expect("the socket is made");
    assert_eq!(socket.permissions().mode() & 0o7777, 0o600);
    assert_eq!((socket.uid(), socket.gid()), (uid, gid));
    let client = tokio::net::UnixStream::connect(&path)
        .await
        .expect("the user reaches the socket");
    let client = tokio::spawn(answer(client));
    let arrived = said
        .message()
        .await
        .expect("the listen says connections")
        .expect("a connection");
    let came = accept(channel.clone(), arrived.connection, &[b"hi"])
        .await
        .expect("the accept works");
    assert_eq!(came, b"from inside");
    assert_eq!(client.await.expect("the client ends"), b"hi");
    let again = InitClient::new(channel.clone())
        .listen(listen_for(&path, &uid.to_string()))
        .await
        .expect_err("the directory is there already");
    in_use(&again);
    drop(said);
    assert!(gone(&path).await, "the socket is gone once the listen ends");
    assert!(gone(&own).await, "its directory is gone too");
    drop(running);
}

#[tokio::test]
async fn a_socket_for_a_user_where_anything_is_already_is_refused_and_that_thing_is_left_as_it_is()
{
    let tmp = tempfile::tempdir().expect("a directory like /tmp");
    let made_first = tmp.path().join("ssh-made-first");
    std::fs::create_dir(&made_first).expect("someone makes the directory first");
    let pointing = tmp.path().join("ssh-pointing");
    let elsewhere = tempfile::tempdir().expect("a directory elsewhere");
    std::os::unix::fs::symlink(elsewhere.path(), &pointing).expect("someone points it elsewhere");
    let (uid, _) = me();
    let assets = assets();
    let (running, channel) = start(&assets).await;
    for taken in [&made_first, &pointing] {
        let refused = InitClient::new(channel.clone())
            .listen(listen_for(&taken.join("agent.sock"), &uid.to_string()))
            .await
            .expect_err("something is there already");
        in_use(&refused);
    }
    assert!(made_first.is_dir());
    assert_eq!(std::fs::read_dir(&made_first).expect("readable").count(), 0);
    assert!(std::fs::symlink_metadata(&pointing).is_ok_and(|it| it.file_type().is_symlink()));
    assert_eq!(
        std::fs::read_dir(elsewhere.path())
            .expect("readable")
            .count(),
        0
    );
    drop(running);
}

#[tokio::test]
async fn a_socket_for_a_user_the_machine_does_not_have_is_no_such_user() {
    let tmp = tempfile::tempdir().expect("a directory like /tmp");
    let own = tmp.path().join("ssh-nobody-has");
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let refused = InitClient::new(channel)
        .listen(listen_for(&own.join("agent.sock"), "no-such-user-here"))
        .await
        .expect_err("no such user");
    assert_eq!(refused.code(), Code::InvalidArgument, "{refused:?}");
    assert!(
        virtax_program::failure_detail::<virtax_init_proto::init::NoSuchUser>(
            &refused,
            "virtax.init.NoSuchUser"
        )
        .is_some(),
        "{refused:?}"
    );
    assert!(std::fs::symlink_metadata(&own).is_err(), "nothing is made");
    drop(running);
}

/// The user the session runs as and a second user of the same machine.
const SESSION: (u32, u32, &str) = (65534, 65534, "nobody");
const OTHER: (u32, u32) = (1, 1);

fn as_user((uid, gid): (u32, u32), program: &str, args: &[&std::ffi::OsStr]) -> bool {
    std::os::unix::process::CommandExt::gid(
        std::os::unix::process::CommandExt::uid(&mut std::process::Command::new(program), uid),
        gid,
    )
    .args(args)
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .status()
    .is_ok_and(|status| status.success())
}

fn reaches(user: (u32, u32), path: &std::path::Path) -> bool {
    as_user(
        user,
        "python3",
        &[
            "-c".as_ref(),
            "import socket, sys; socket.socket(socket.AF_UNIX).connect(sys.argv[1])".as_ref(),
            path.as_os_str(),
        ],
    )
}

#[tokio::test]
#[ignore = "needs root: ./check runs it with sudo"]
async fn as_root_another_user_can_neither_make_a_users_socket_first_nor_reach_it() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    assert_eq!(me().0, 0, "the test acts as two users, so it runs as root");
    let (uid, gid, name) = SESSION;
    let tmp = tempfile::tempdir().expect("a directory like /tmp");
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o1777))
        .expect("anyone may make things in it, as in /tmp");
    let assets = assets();
    let (running, channel) = start(&assets).await;

    let taken = tmp.path().join("ssh-taken");
    assert!(
        as_user(OTHER, "mkdir", &[taken.as_os_str()]),
        "the other user makes it first"
    );
    let refused = InitClient::new(channel.clone())
        .listen(listen_for(&taken.join("agent.sock"), name))
        .await
        .expect_err("a directory made first is never used");
    in_use(&refused);
    let left = std::fs::symlink_metadata(&taken).expect("left as it was");
    assert_eq!((left.uid(), left.gid()), OTHER);
    assert_eq!(std::fs::read_dir(&taken).expect("readable").count(), 0);

    let own = tmp.path().join("ssh-own");
    let path = own.join("agent.sock");
    let mut said = InitClient::new(channel.clone())
        .listen(listen_for(&path, name))
        .await
        .expect("the listen works")
        .into_inner();
    let made = std::fs::symlink_metadata(&own).expect("the directory is made");
    assert_eq!((made.uid(), made.gid()), (uid, gid));
    assert_eq!(made.permissions().mode() & 0o7777, 0o700);
    assert!(
        !reaches(OTHER, &path),
        "the other user cannot reach the socket"
    );
    assert!(
        !as_user(OTHER, "touch", &[own.join("planted").as_os_str()]),
        "nor put anything beside it"
    );
    assert!(reaches((uid, gid), &path), "the session's user reaches it");
    let arrived = tokio::time::timeout(std::time::Duration::from_secs(10), said.message())
        .await
        .expect("the connection is said in time")
        .expect("the listen says connections");
    assert!(arrived.is_some());
    drop(said);
    assert!(gone(&own).await, "the directory goes when the listen ends");
    drop(running);
}

/// How many sockets the race below asks init for.
const RACE_ROUNDS: usize = 3000;

/// Swaps every agent socket it can reach under the directory for a link to the
/// victim, until told to stop, and writes how many it swapped.
const ATTACKER: &str = r#"
import os, sys
tmp, victim, stop, counted = sys.argv[1:5]
swapped = 0
while not os.path.exists(stop):
    try:
        names = os.listdir(tmp)
    except OSError:
        continue
    for name in names:
        if not name.startswith("ssh-race-"):
            continue
        socket = os.path.join(tmp, name, "agent.sock")
        try:
            os.unlink(socket)
            os.symlink(victim, socket)
            swapped += 1
        except OSError:
            pass
with open(counted, "w") as out:
    out.write(str(swapped))
"#;

#[tokio::test]
#[ignore = "needs root: ./check runs it with sudo"]
async fn as_root_a_user_racing_the_socket_made_for_them_never_changes_a_file_outside_it() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    assert_eq!(me().0, 0, "the test acts as two users, so it runs as root");
    let (uid, gid, name) = SESSION;
    let tmp = tempfile::tempdir().expect("a directory like /tmp");
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o1777))
        .expect("anyone may make things in it, as in /tmp");
    let victim = tmp.path().join("victim");
    std::fs::write(&victim, b"root's").expect("a file of root's");
    std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o644))
        .expect("readable by all");
    let stop = tmp.path().join("stop");
    let counted = tmp.path().join("counted");
    std::fs::write(&counted, b"").expect("a place for the count");
    std::os::unix::fs::chown(&counted, Some(uid), Some(gid)).expect("the attacker's to write");
    let mut attacker = std::os::unix::process::CommandExt::gid(
        std::os::unix::process::CommandExt::uid(&mut std::process::Command::new("python3"), uid),
        gid,
    )
    .args([
        "-c".as_ref(),
        ATTACKER.as_ref(),
        tmp.path().as_os_str(),
        victim.as_os_str(),
        stop.as_os_str(),
        counted.as_os_str(),
    ])
    .spawn()
    .expect("the attacker starts");
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let mut refused = 0;
    for round in 0..RACE_ROUNDS {
        let path = tmp
            .path()
            .join(format!("ssh-race-{round}"))
            .join("agent.sock");
        match InitClient::new(channel.clone())
            .listen(listen_for(&path, name))
            .await
        {
            Ok(said) => drop(said),
            Err(_) => refused += 1,
        }
    }
    std::fs::write(&stop, b"").expect("the attacker is told to stop");
    let ended = attacker.wait().expect("the attacker ends");
    assert!(ended.success(), "the attacker ran to its end");
    let swapped = std::fs::read_to_string(&counted).expect("the count");
    eprintln!("{RACE_ROUNDS} rounds, {refused} refused, the attacker swapped {swapped} sockets");
    let seen = std::fs::symlink_metadata(&victim).expect("the victim is there");
    assert_eq!(
        (seen.uid(), seen.gid(), seen.permissions().mode() & 0o7777),
        (0, 0, 0o644),
        "init never changes a file outside the directory it made"
    );
    assert_eq!(std::fs::read(&victim).expect("readable"), b"root's");
    drop(running);
}
