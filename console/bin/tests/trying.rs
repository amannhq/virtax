use std::net::SocketAddr;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::Server;
use tonic::{Request, Response, Status};
use virtax_cluster::proto::Placed;
use virtax_control_api::machine::GetRequest;
use virtax_control_api::machine::machine_server::{Machine, MachineServer};
use virtax_program::testing::loopback;

const KEY: &str = "try-secret-1";

struct Fake;

#[tonic::async_trait]
impl Machine for Fake {
    async fn get(&self, request: Request<GetRequest>) -> Result<Response<Placed>, Status> {
        let caller = virtax_control_api::proof::carried(request.metadata())
            .ok_or_else(|| Status::permission_denied("the call does not prove who is calling"))?
            .to_owned();
        Ok(Response::new(Placed {
            id: request.into_inner().machine,
            name: caller,
            ..Placed::default()
        }))
    }
}

async fn ask(at: SocketAddr, body: &str) -> String {
    let started = Instant::now();
    let mut stream = loop {
        match TcpStream::connect(at).await {
            Ok(stream) => break stream,
            Err(_) => {
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "the console never listened"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    let request = format!(
        "POST /console/ask HTTP/1.1\r\nHost: console\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("the console takes the request");
    let mut answer = String::new();
    stream
        .read_to_string(&mut answer)
        .await
        .expect("the console answers");
    answer
}

#[tokio::test]
async fn with_a_try_key_every_ask_carries_it_and_the_key_is_never_logged() {
    let host = loopback();
    let control = TcpListener::bind(SocketAddr::new(host.into(), virtax_client::api::PORT))
        .await
        .expect("the control port is free");
    tokio::spawn(
        Server::builder()
            .add_service(MachineServer::new(Fake))
            .serve_with_incoming(TcpListenerStream::new(control)),
    );
    let at = SocketAddr::new(host.into(), 7480);
    let mut console = Command::new(env!("CARGO_BIN_EXE_virtax-console"))
        .args(["--listen", &at.to_string(), "--control", &host.to_string()])
        .env("VIRTAX_CONSOLE_TRY_KEY", KEY)
        .env("NO_COLOR", "1")
        .stderr(Stdio::piped())
        .spawn()
        .expect("the console starts");

    let answer = ask(
        at,
        r#"{"area":"machine","operation":"get","request":{"machine":"m-1"}}"#,
    )
    .await;

    console.kill().expect("the console stops");
    let output = console.wait_with_output().expect("the console ends");
    let logged = String::from_utf8_lossy(&output.stderr);
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let (_, body) = answer
        .split_once("\r\n\r\n")
        .expect("the answer has a body");
    let placed: Value = serde_json::from_str(body).expect("the body is JSON");
    assert_eq!(placed["id"], json!("m-1"));
    assert_eq!(placed["name"], json!(KEY));
    assert!(logged.contains("for trying only"), "{logged}");
    assert!(!logged.contains(KEY), "{logged}");
}

#[tokio::test]
async fn without_the_variable_a_browser_without_a_session_is_unproven() {
    let host = loopback();
    let at = SocketAddr::new(host.into(), 7481);
    let mut console = Command::new(env!("CARGO_BIN_EXE_virtax-console"))
        .args(["--listen", &at.to_string(), "--control", &host.to_string()])
        .env_remove("VIRTAX_CONSOLE_TRY_KEY")
        .stderr(Stdio::null())
        .spawn()
        .expect("the console starts");

    let answer = ask(
        at,
        r#"{"area":"machine","operation":"get","request":{"machine":"m-1"}}"#,
    )
    .await;

    console.kill().expect("the console stops");
    console.wait().expect("the console ends");
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
    let (_, body) = answer
        .split_once("\r\n\r\n")
        .expect("the answer has a body");
    let failure: Value = serde_json::from_str(body).expect("the body is JSON");
    assert_eq!(
        failure,
        json!({ "failure": "forbidden", "reason": "the call does not prove who is calling" })
    );
}
