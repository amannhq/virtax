use std::net::SocketAddr;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use virtax_program::testing::{Running, loopback};

const TEXT_FRAME: u8 = 0x81;
const CLOSE_FRAME: u8 = 0x88;
const LONGER: u8 = 126;

async fn exchange(running: &mut Running, at: SocketAddr, request: &str) -> Vec<u8> {
    let started = Instant::now();
    let mut stream = loop {
        match TcpStream::connect(at).await {
            Ok(stream) => break stream,
            Err(_) => {
                assert_eq!(
                    running.exited(),
                    None,
                    "the console exited before it listened"
                );
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "the console never listened"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    stream
        .write_all(request.as_bytes())
        .await
        .expect("the console takes the request");
    let mut answer = Vec::new();
    stream
        .read_to_end(&mut answer)
        .await
        .expect("the console answers");
    answer
}

async fn send(
    running: &mut Running,
    at: SocketAddr,
    method: &str,
    path: &str,
    body: &str,
) -> String {
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: console\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    String::from_utf8(exchange(running, at, &request).await).expect("the answer is text")
}

fn body(answer: &str) -> Value {
    let (_, body) = answer
        .split_once("\r\n\r\n")
        .expect("the answer has a body");
    serde_json::from_str(body).expect("the body is JSON")
}

fn frames(mut bytes: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut frames = Vec::new();
    while let [kind, length, rest @ ..] = bytes {
        let (length, rest) = match *length {
            LONGER => {
                let [high, low, rest @ ..] = rest else {
                    panic!("a frame is cut short")
                };
                (usize::from(u16::from_be_bytes([*high, *low])), rest)
            }
            length => (usize::from(length), rest),
        };
        let (payload, rest) = rest.split_at(length);
        frames.push((*kind, payload.to_vec()));
        bytes = rest;
    }
    frames
}

#[tokio::test]
async fn starts_answers_and_stops() {
    let host = loopback();
    let at = SocketAddr::new(host.into(), 7480);
    drop(
        std::net::TcpListener::bind(SocketAddr::new(host.into(), virtax_client::api::PORT))
            .expect("no control API answers on the test's own address"),
    );
    let config =
        std::env::temp_dir().join(format!("virtax-console-start-{}.toml", std::process::id()));
    std::fs::write(
        &config,
        "[common]\ncontrols = []\nranges = []\nkek = \"kek\"\nnode_key = \"node\"\n\n[own]\nname = \"ctl-0\"\nat = \"127.0.0.1\"\n",
    )
    .expect("the configuration is written");
    let mut running = Running::start_alone(
        env!("CARGO_BIN_EXE_virtax-console"),
        &[
            "--listen",
            &at.to_string(),
            "--control",
            &host.to_string(),
            "--config",
            &config.to_string_lossy(),
        ],
    );

    let elsewhere = send(&mut running, at, "POST", "/console/anything", "").await;
    assert!(elsewhere.starts_with("HTTP/1.1 404"), "{elsewhere}");

    for path in ["/", "/machines/web-1", "/console/ask"] {
        let page = send(&mut running, at, "GET", path, "").await;
        if cfg!(debug_assertions) {
            assert!(page.starts_with("HTTP/1.1 404"), "{page}");
        } else {
            assert!(page.starts_with("HTTP/1.1 200"), "{page}");
            assert!(page.contains("<div id=\"root\"></div>"), "{page}");
        }
    }

    let unproven =
        json!({ "failure": "forbidden", "reason": "the call does not prove who is calling" });
    let asked = send(
        &mut running,
        at,
        "POST",
        "/console/ask",
        r#"{"area":"machine","operation":"list","request":{}}"#,
    )
    .await;
    assert!(asked.starts_with("HTTP/1.1 403"), "{asked}");
    assert_eq!(body(&asked), unproven);

    let signed_out = send(&mut running, at, "POST", "/console/signOut", "").await;
    assert!(signed_out.starts_with("HTTP/1.1 403"), "{signed_out}");
    assert_eq!(body(&signed_out), unproven);

    let provider = send(
        &mut running,
        at,
        "POST",
        "/console/ask",
        r#"{"area":"access","operation":"provider"}"#,
    )
    .await;
    assert!(provider.starts_with("HTTP/1.1 503"), "{provider}");
    assert_eq!(body(&provider)["failure"], "unavailable");

    let kept = send(
        &mut running,
        at,
        "POST",
        "/console/ask",
        r#"{"area":"access","operation":"begin"}"#,
    )
    .await;
    assert!(kept.starts_with("HTTP/1.1 400"), "{kept}");

    let not_json = send(&mut running, at, "POST", "/console/ask", "{").await;
    assert!(not_json.starts_with("HTTP/1.1 400"), "{not_json}");
    assert_eq!(body(&not_json)["failure"], "invalid");

    let signed_in = send(
        &mut running,
        at,
        "POST",
        "/console/signedIn",
        r#"{"answer":"https://console.example.com/?code=1"}"#,
    )
    .await;
    assert!(signed_in.starts_with("HTTP/1.1 404"), "{signed_in}");
    assert_eq!(
        body(&signed_in),
        json!({ "failure": "missing", "reason": "no such sign-in is under way; it may have taken too long" })
    );

    let upgrade = "GET /live/follow?area=cluster&operation=leadership&request=%7B%7D HTTP/1.1\r\nHost: console\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n";
    let followed = exchange(&mut running, at, upgrade).await;
    let split = followed
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("the upgrade has headers");
    let (head, rest) = followed.split_at(split + 4);
    let head = String::from_utf8_lossy(head);
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    let frames = frames(rest);
    let [(TEXT_FRAME, failure), (CLOSE_FRAME, _)] = frames.as_slice() else {
        panic!("not one failure and a close: {frames:?}")
    };
    let failure: Value = serde_json::from_slice(failure).expect("the failure is JSON");
    assert_eq!(failure, unproven);

    assert!(running.stop().await.success());
    std::fs::remove_file(&config).expect("the configuration is removed");
}
