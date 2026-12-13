use std::net::{Ipv4Addr, SocketAddr};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use virtax_console::{Api, Proving, Token};

const SHIELDS: [&str; 5] = [
    "x-frame-options: deny",
    "content-security-policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
    "strict-transport-security: max-age=63072000\r\n",
    "x-content-type-options: nosniff",
    "referrer-policy: strict-origin-when-cross-origin",
];

async fn console() -> SocketAddr {
    let unreached = TcpListener::bind(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0))
        .await
        .expect("a port is free");
    let control = unreached.local_addr().expect("the listener has an address");
    let api = Api::new(virtax_client::reach_addresses(vec![control], None).route());
    let router = virtax_console::console(api, Proving::Tried(Token::new("try".to_owned())));
    let listener = TcpListener::bind(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0))
        .await
        .expect("a port is free");
    let at = listener.local_addr().expect("the listener has an address");
    tokio::spawn(async move { axum::serve(listener, router).await });
    at
}

async fn send(at: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(at).await.expect("the console listens");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("the console takes the request");
    let mut answer = Vec::new();
    let mut chunk = [0; 4096];
    while !answer.windows(4).any(|end| end == b"\r\n\r\n") {
        let read = stream.read(&mut chunk).await.expect("the console answers");
        if read == 0 {
            break;
        }
        answer.extend_from_slice(&chunk[..read]);
    }
    String::from_utf8_lossy(&answer).into_owned()
}

fn head(answer: &str) -> String {
    answer
        .split_once("\r\n\r\n")
        .map_or(answer, |(head, _)| head)
        .to_ascii_lowercase()
        + "\r\n"
}

#[tokio::test]
async fn every_answer_forbids_framing_sniffing_and_plain_http() {
    let at = console().await;
    let page = send(
        at,
        "GET / HTTP/1.1\r\nHost: console\r\nConnection: close\r\n\r\n",
    )
    .await;
    let elsewhere = send(
        at,
        "GET /machines/mch_1 HTTP/1.1\r\nHost: console\r\nConnection: close\r\n\r\n",
    )
    .await;
    let proving = send(
        at,
        "POST /console/proving HTTP/1.1\r\nHost: console\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    )
    .await;
    let cross_site = send(
        at,
        "POST /console/ask HTTP/1.1\r\nHost: console\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    )
    .await;
    let asset = send(
        at,
        "GET /assets/index.js HTTP/1.1\r\nHost: console\r\nConnection: close\r\n\r\n",
    )
    .await;
    let follow = send(
        at,
        "GET /live/follow?area=machine&operation=watch HTTP/1.1\r\nHost: console\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
    )
    .await;
    assert!(follow.starts_with("HTTP/1.1 101"), "{follow}");
    assert!(proving.starts_with("HTTP/1.1 200"), "{proving}");
    assert!(cross_site.starts_with("HTTP/1.1 403"), "{cross_site}");
    for answer in [&page, &elsewhere, &asset, &follow, &proving, &cross_site] {
        let head = head(answer);
        for shield in SHIELDS {
            assert!(head.contains(shield), "{shield} missing from {head}");
        }
    }
}
