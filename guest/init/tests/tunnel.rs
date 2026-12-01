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
        })
        .await
        .expect_err("the port is taken");
    assert_eq!(refused.code(), Code::FailedPrecondition, "{refused:?}");
    let detail: InUse = virtax_program::failure_detail(&refused, "virtax.init.InUse")
        .expect("the failure names InUse");
    assert_eq!(detail, InUse {});
    drop(running);
}
