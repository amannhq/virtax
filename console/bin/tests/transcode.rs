use std::net::{Ipv4Addr, SocketAddr};

use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::codegen::BoxStream;
use tonic::transport::Server;
use tonic::{Code, Request, Response, Status};
use virtax_console::{Api, Asked, Call, Class, Token};
use virtax_control_api::cluster::cluster_server::{Cluster, ClusterServer};
use virtax_control_api::cluster::{
    Control, LeadershipAnswer, LeadershipRequest, NoSuchNode, Placed,
};
use virtax_control_api::machine::machine_server::{Machine, MachineServer};
use virtax_control_api::machine::{CreateRequest, GetRequest};
use virtax_machine::proto::{Phase, Shape, shape::BootBy};

struct Fake;

fn proof<T>(request: &Request<T>) -> String {
    request
        .metadata()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned()
}

#[tonic::async_trait]
impl Machine for Fake {
    async fn get(&self, request: Request<GetRequest>) -> Result<Response<Placed>, Status> {
        let label = proof(&request);
        let machine = request.into_inner().machine;
        if machine == "gone" {
            return Err(virtax_program::failure(
                Code::NotFound,
                "no such node",
                "virtax.control.cluster.NoSuchNode",
                &NoSuchNode {
                    node: "worker-9".to_owned(),
                },
            ));
        }
        Ok(Response::new(Placed {
            id: machine,
            label,
            shape: Some(Shape {
                cpus: 2,
                memory: 1 << 40,
                most: None,
                boot: Some(BootBy::Firmware.into()),
                devices: Vec::new(),
            }),
            on: "worker-1".to_owned(),
            phase: Phase::Running.into(),
            wanted: Phase::Paused.into(),
        }))
    }

    async fn create(&self, request: Request<CreateRequest>) -> Result<Response<Placed>, Status> {
        let created = request.into_inner();
        Ok(Response::new(Placed {
            id: "made".to_owned(),
            label: created.label,
            shape: Some(Shape {
                cpus: created.cpus,
                memory: created.memory,
                most: None,
                boot: created.boot,
                devices: Vec::new(),
            }),
            on: String::new(),
            phase: Phase::Stopped.into(),
            wanted: Phase::Stopped.into(),
        }))
    }
}

#[tonic::async_trait]
impl Cluster for Fake {
    async fn leadership(
        &self,
        request: Request<LeadershipRequest>,
    ) -> Result<Response<BoxStream<LeadershipAnswer>>, Status> {
        let at = proof(&request);
        let leader = |name: &str| {
            Ok(LeadershipAnswer {
                leader: Some(Control {
                    name: name.to_owned(),
                    at: at.clone(),
                }),
            })
        };
        let answers = vec![
            leader("ctl-0"),
            leader("ctl-1"),
            Err(Status::unavailable("no leader")),
        ];
        Ok(Response::new(Box::pin(tokio_stream::iter(answers))))
    }
}

async fn fake() -> Api {
    let listener = TcpListener::bind(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0))
        .await
        .expect("a port is free");
    let at = listener.local_addr().expect("the listener has an address");
    tokio::spawn(
        Server::builder()
            .add_service(MachineServer::new(Fake))
            .add_service(ClusterServer::new(Fake))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let channel = virtax_program::tcp_channel(&at.ip().to_string(), at.port()).expect("an address");
    Api::new(channel)
}

fn asked(area: &str, operation: &str, request: Value) -> Asked {
    Asked::parse(Call {
        area: area.to_owned(),
        operation: operation.to_owned(),
        request,
    })
    .expect("the call is one the page may make")
}

fn token() -> Token {
    Token::new("secret-token".to_owned())
}

#[tokio::test]
async fn an_answer_comes_back_as_json_with_the_spec_names() {
    let api = fake().await;

    let answer = api
        .ask(
            asked("machine", "get", json!({ "machine": "m-1" })),
            Some(&token()),
        )
        .await
        .expect("the machine is there");

    assert_eq!(
        answer,
        json!({
            "id": "m-1",
            "label": "Bearer secret-token",
            "shape": { "cpus": 2, "memory": 1u64 << 40, "boot": "firmware", "devices": [] },
            "on": "worker-1",
            "phase": "running",
            "wanted": "paused",
        })
    );
}

#[tokio::test]
async fn a_request_takes_the_spec_names_of_enums() {
    let api = fake().await;

    let answer = api
        .ask(
            asked(
                "machine",
                "create",
                json!({ "label": "web-1", "cpus": 4, "memory": 1024, "boot": "kernel" }),
            ),
            Some(&token()),
        )
        .await
        .expect("the machine is made");

    assert_eq!(answer["label"], "web-1");
    assert_eq!(answer["shape"]["cpus"], 4);
    assert_eq!(answer["shape"]["boot"], "kernel");
}

#[tokio::test]
async fn a_failure_keeps_its_class_reason_and_details() {
    let api = fake().await;

    let failure = api
        .ask(
            asked("machine", "get", json!({ "machine": "gone" })),
            Some(&token()),
        )
        .await
        .expect_err("the machine is gone");

    assert_eq!(
        failure.to_json(),
        json!({ "failure": "missing", "reason": "no such node", "node": "worker-9" })
    );
}

#[tokio::test]
async fn a_request_the_operation_does_not_take_is_invalid() {
    let api = fake().await;

    let failure = api
        .ask(
            asked("machine", "get", json!({ "nothing": 1 })),
            Some(&token()),
        )
        .await
        .expect_err("the request is wrong");

    assert_eq!(failure.class, Class::Invalid);
}

#[tokio::test]
async fn an_operation_not_built_yet_is_unavailable() {
    let api = fake().await;

    let stub = api
        .ask(asked("machine", "list", json!({})), Some(&token()))
        .await
        .expect_err("the fake has no list");
    let area = api
        .ask(asked("access", "me", json!({})), Some(&token()))
        .await
        .expect_err("there is no access area yet");
    let operation = api
        .ask(asked("machine", "fly", json!({})), Some(&token()))
        .await
        .expect_err("there is no such operation");

    assert_eq!(stub.class, Class::Unavailable);
    assert_eq!(area.class, Class::Unavailable);
    assert_eq!(area.details["area"], "access");
    assert_eq!(operation.class, Class::Unavailable);
}

#[tokio::test]
async fn the_page_cannot_ask_what_the_console_does_itself() {
    for operation in ["begin", "finish", "signOut", "pair", "paired"] {
        let refused = Asked::parse(Call {
            area: "access".to_owned(),
            operation: operation.to_owned(),
            request: json!({}),
        })
        .expect_err("the console keeps this operation");
        assert_eq!(refused.class, Class::Invalid);
    }
}

#[tokio::test]
async fn a_stream_is_followed_and_ends_with_its_failure() {
    let api = fake().await;

    let asking = api
        .ask(asked("cluster", "leadership", json!({})), Some(&token()))
        .await
        .expect_err("a stream is not asked");
    let following = api
        .follow(asked("cluster", "leadership", json!({})), Some(&token()))
        .expect("the stream can be followed");
    assert!(following.input.is_none());
    let mut answers = following.opening.open().await.expect("the stream opens");
    let mut items = Vec::new();
    while let Some(item) = answers.next().await {
        items.push(item);
    }

    assert_eq!(asking.class, Class::Invalid);
    assert_eq!(
        items,
        vec![
            Ok(json!({ "leader": { "name": "ctl-0", "at": "Bearer secret-token" } })),
            Ok(json!({ "leader": { "name": "ctl-1", "at": "Bearer secret-token" } })),
            Err(virtax_console::Failure::new(
                Class::Unavailable,
                "no leader"
            )),
        ]
    );
}

#[tokio::test]
async fn an_operation_that_answers_once_is_not_followed() {
    let api = fake().await;

    let refused = api
        .follow(
            asked("machine", "get", json!({ "machine": "m-1" })),
            Some(&token()),
        )
        .err()
        .expect("get answers once");

    assert_eq!(refused.class, Class::Invalid);
}
