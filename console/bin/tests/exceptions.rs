use std::net::{Ipv4Addr, SocketAddr};

use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::codegen::BoxStream;
use tonic::transport::Server;
use tonic::{Request, Response, Status, Streaming};
use virtax_cluster::proto::{Certificate, Host, Person, Placed, certificate, host};
use virtax_console::{Api, Asked, Call, Token};
use virtax_control_api::access::access_server::{Access, AccessServer};
use virtax_control_api::access::{MeAnswer, MeRequest, me_answer};
use virtax_control_api::certificate::GetRequest as CertificateRequest;
use virtax_control_api::certificate::certificate_server::{
    Certificate as CertificateService, CertificateServer,
};
use virtax_control_api::disk::disk_server::{Disk as DiskService, DiskServer};
use virtax_control_api::disk::{FromImageRequest, credentials};
use virtax_control_api::host::host_server::{Host as HostService, HostServer};
use virtax_control_api::host::{CreateRequest as HostRequest, certificate_choice};
use virtax_control_api::inside::inside_server::{Inside as InsideService, InsideServer};
use virtax_control_api::inside::{ExecRequest, Written, exec_request, written};
use virtax_control_api::machine::machine_server::{Machine, MachineServer};
use virtax_control_api::machine::{CreateRequest, PlugRequest};
use virtax_machine::proto::{Disk, SecretRef, Shape, start};

struct Fake;

fn secret(reference: &SecretRef) -> String {
    format!("{}/{}", reference.store, reference.name)
}

#[tonic::async_trait]
impl Access for Fake {
    async fn me(&self, request: Request<MeRequest>) -> Result<Response<MeAnswer>, Status> {
        let caller = virtax_control_api::proof::carried(request.metadata()).unwrap_or("");
        let with = match caller {
            "session-token" => me_answer::With::Session(true),
            key => me_answer::With::Key(key.to_owned()),
        };
        Ok(Response::new(MeAnswer {
            person: Some(Person {
                id: "p-1".to_owned(),
                email: "laur@boxd.sh".to_owned(),
                name: None,
            }),
            with: Some(with),
        }))
    }
}

#[tonic::async_trait]
impl Machine for Fake {
    async fn plug(&self, request: Request<PlugRequest>) -> Result<Response<Placed>, Status> {
        let plugged = request.into_inner();
        Ok(Response::new(Placed {
            id: plugged.machine,
            shape: Some(Shape {
                devices: plugged.device.into_iter().collect(),
                ..Shape::default()
            }),
            ..Placed::default()
        }))
    }

    async fn create(&self, request: Request<CreateRequest>) -> Result<Response<Placed>, Status> {
        let created = request.into_inner();
        let from = created.start.and_then(|start| start.from);
        let placed = match from {
            Some(start::From::Oci(oci)) => Placed {
                id: format!("oci:{}", oci.disk),
                shape: oci.size.map(|size| Shape {
                    cpus: size.cpus,
                    memory: size.memory,
                    ..Shape::default()
                }),
                inside: oci.inside,
                ..Placed::default()
            },
            Some(start::From::Efi(efi)) => Placed {
                id: format!("efi:{}", efi.disk),
                ..Placed::default()
            },
            Some(start::From::Point(point)) => Placed {
                id: format!("point:{}:{}", point.point, point.disk),
                ..Placed::default()
            },
            None => return Err(Status::invalid_argument("no start")),
        };
        Ok(Response::new(Placed {
            name: created
                .described
                .and_then(|described| described.name)
                .unwrap_or_default(),
            ..placed
        }))
    }
}

#[tonic::async_trait]
impl DiskService for Fake {
    async fn from_image(
        &self,
        request: Request<FromImageRequest>,
    ) -> Result<Response<Disk>, Status> {
        let asked = request.into_inner();
        let credentials = asked.credentials.unwrap_or_default();
        let password = match credentials.password {
            Some(credentials::Password::Text(text)) => format!("text:{text}"),
            Some(credentials::Password::Secret(reference)) => {
                format!("secret:{}", secret(&reference))
            }
            None => "none".to_owned(),
        };
        Ok(Response::new(Disk {
            id: password,
            name: credentials.username,
            ..Disk::default()
        }))
    }
}

#[tonic::async_trait]
impl HostService for Fake {
    async fn create(&self, request: Request<HostRequest>) -> Result<Response<Host>, Status> {
        let asked = request.into_inner();
        let (certificate, dns) = match asked.certificate.and_then(|choice| choice.choice) {
            Some(certificate_choice::Choice::Certificate(id)) => (
                Some(id),
                host::Dns::Cluster(host::ByCluster {
                    zone: "z-1".to_owned(),
                }),
            ),
            Some(certificate_choice::Choice::Issuer(issuer)) => (
                Some(format!("from:{issuer}")),
                host::Dns::Owner(host::ByOwner {
                    addresses: vec!["203.0.113.7".to_owned()],
                }),
            ),
            None => (
                None,
                host::Dns::Owner(host::ByOwner {
                    addresses: Vec::new(),
                }),
            ),
        };
        Ok(Response::new(Host {
            id: "h-1".to_owned(),
            hostname: asked.hostname,
            certificate,
            from: asked.from.map(|from| from.blocks).unwrap_or_default(),
            dns: Some(dns),
            ..Host::default()
        }))
    }
}

#[tonic::async_trait]
impl CertificateService for Fake {
    async fn get(
        &self,
        request: Request<CertificateRequest>,
    ) -> Result<Response<Certificate>, Status> {
        let id = request.into_inner().certificate;
        let source = match id.as_str() {
            "made-elsewhere" => certificate::Source::Secrets(certificate::FromSecrets {
                certificate: Some(SecretRef {
                    store: "tls".to_owned(),
                    name: "cert".to_owned(),
                }),
                key: Some(SecretRef {
                    store: "tls".to_owned(),
                    name: "key".to_owned(),
                }),
            }),
            _ => certificate::Source::Issuer(certificate::FromIssuer {
                issuer: "letsencrypt".to_owned(),
            }),
        };
        Ok(Response::new(Certificate {
            id,
            source: Some(source),
            ..Certificate::default()
        }))
    }
}

#[tonic::async_trait]
impl InsideService for Fake {
    async fn exec(
        &self,
        request: Request<Streaming<ExecRequest>>,
    ) -> Result<Response<BoxStream<Written>>, Status> {
        let mut asked = request.into_inner();
        let Some(Ok(ExecRequest {
            request: Some(exec_request::Request::Start(start)),
        })) = asked.next().await
        else {
            return Err(Status::invalid_argument("the first message starts"));
        };
        let exec = start.exec.unwrap_or_default();
        let said = format!(
            "{} {} {:?}",
            start.machine,
            exec.command.join(" "),
            exec.cwd
        );
        let written = vec![Ok(Written {
            written: Some(written::Written::Output(said.into_bytes())),
        })];
        Ok(Response::new(Box::pin(tokio_stream::iter(written))))
    }
}

async fn fake() -> Api {
    let listener = TcpListener::bind(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0))
        .await
        .expect("a port is free");
    let at = listener.local_addr().expect("the listener has an address");
    tokio::spawn(
        Server::builder()
            .add_service(AccessServer::new(Fake))
            .add_service(MachineServer::new(Fake))
            .add_service(DiskServer::new(Fake))
            .add_service(HostServer::new(Fake))
            .add_service(CertificateServer::new(Fake))
            .add_service(InsideServer::new(Fake))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    Api::new(virtax_client::reach_addresses(vec![at], None).route())
}

async fn ask(api: &Api, area: &str, operation: &str, request: Value, token: &str) -> Value {
    let asked = Asked::parse(Call {
        area: area.to_owned(),
        operation: operation.to_owned(),
        request,
    })
    .expect("the call is one the page may make");
    api.ask(asked, Some(&Token::new(token.to_owned())))
        .await
        .unwrap_or_else(|failure| panic!("{area}.{operation} failed: {failure:?}"))
}

#[tokio::test]
async fn who_is_calling_is_with_a_session_or_a_key() {
    let api = fake().await;

    let session = ask(&api, "access", "me", json!({}), "session-token").await;
    let key = ask(&api, "access", "me", json!({}), "k-1").await;

    assert_eq!(session["with"], "session");
    assert_eq!(key["with"], "k-1");
    assert_eq!(
        session["person"],
        json!({ "id": "p-1", "email": "laur@boxd.sh" })
    );
}

#[tokio::test]
async fn egress_is_true_false_or_rules_with_ports_or_ranges() {
    let api = fake().await;
    let device = json!({
        "kind": "net",
        "name": "eth0",
        "network": "n-1",
        "egress": [
            { "action": "allow", "to": "10.0.0.0/8", "protocol": "tcp", "ports": [22, { "from": 8000, "to": 8999 }] },
            { "action": "deny", "to": "0.0.0.0/0" },
        ],
    });

    let ruled = ask(
        &api,
        "machine",
        "plug",
        json!({ "machine": "m-1", "device": device }),
        "t",
    )
    .await;
    let open = ask(
        &api,
        "machine",
        "plug",
        json!({ "machine": "m-1", "device": { "kind": "net", "name": "eth1", "network": "n-1", "egress": true } }),
        "t",
    )
    .await;

    let mut expected = device;
    expected["egress"][1]["ports"] = json!([]);
    assert_eq!(ruled["shape"]["devices"][0], expected);
    assert_eq!(open["shape"]["devices"][0]["egress"], true);
}

#[tokio::test]
async fn a_machine_starts_from_a_disk_or_a_point_with_its_size_and_inside_beside() {
    let api = fake().await;

    let oci = ask(
        &api,
        "machine",
        "create",
        json!({
            "from": { "kind": "oci", "disk": "d-1" },
            "cpus": 2,
            "memory": 1024,
            "command": ["nginx"],
            "workdir": "/srv",
            "env": { "MODE": "prod", "TOKEN": { "store": "s-1", "name": "token" } },
            "envFrom": ["s-2"],
            "services": [],
            "name": "web-1",
        }),
        "t",
    )
    .await;
    let point = ask(
        &api,
        "machine",
        "create",
        json!({ "from": { "point": "p-1", "disk": "d-2" } }),
        "t",
    )
    .await;

    assert_eq!(oci["id"], "oci:d-1");
    assert_eq!(oci["name"], "web-1");
    assert_eq!(oci["shape"]["cpus"], 2);
    assert_eq!(oci["shape"]["memory"], 1024);
    assert_eq!(
        oci["inside"],
        json!({
            "command": ["nginx"],
            "args": [],
            "workdir": "/srv",
            "env": { "MODE": "prod", "TOKEN": { "store": "s-1", "name": "token" } },
            "envFrom": ["s-2"],
            "files": [],
            "services": [],
        })
    );
    assert_eq!(point["id"], "point:p-1:d-2");
}

#[tokio::test]
async fn a_password_is_a_text_or_a_secret() {
    let api = fake().await;

    let text = ask(
        &api,
        "disk",
        "fromImage",
        json!({ "image": "ubuntu:24.04", "credentials": { "username": "me", "password": "hunter2" } }),
        "t",
    )
    .await;
    let kept = ask(
        &api,
        "disk",
        "fromImage",
        json!({ "image": "ubuntu:24.04", "credentials": { "username": "me", "password": { "store": "s", "name": "pw" } } }),
        "t",
    )
    .await;

    assert_eq!(text["id"], "text:hunter2");
    assert_eq!(text["name"], "me");
    assert_eq!(kept["id"], "secret:s/pw");
}

#[tokio::test]
async fn a_host_names_a_certificate_or_an_issuer_and_says_who_keeps_its_name() {
    let api = fake().await;
    let to = json!({ "machine": "m-1", "port": 80 });

    let named = ask(
        &api,
        "host",
        "create",
        json!({ "hostname": "a.example.com", "to": to, "certificate": "c-1", "from": ["10.0.0.0/8"] }),
        "t",
    )
    .await;
    let issued = ask(
        &api,
        "host",
        "create",
        json!({ "hostname": "b.example.com", "to": to, "certificate": { "issuer": "letsencrypt" } }),
        "t",
    )
    .await;

    assert_eq!(named["certificate"], "c-1");
    assert_eq!(named["from"], json!(["10.0.0.0/8"]));
    assert_eq!(named["dns"], json!({ "by": "cluster", "zone": "z-1" }));
    assert_eq!(issued["certificate"], "from:letsencrypt");
    assert_eq!(
        issued["dns"],
        json!({ "by": "owner", "addresses": ["203.0.113.7"] })
    );
}

#[tokio::test]
async fn a_certificate_says_where_it_comes_from() {
    let api = fake().await;

    let elsewhere = ask(
        &api,
        "certificate",
        "get",
        json!({ "certificate": "made-elsewhere" }),
        "t",
    )
    .await;
    let issued = ask(
        &api,
        "certificate",
        "get",
        json!({ "certificate": "c-2" }),
        "t",
    )
    .await;

    assert_eq!(
        elsewhere["source"],
        json!({
            "kind": "secrets",
            "certificate": { "store": "tls", "name": "cert" },
            "key": { "store": "tls", "name": "key" },
        })
    );
    assert_eq!(
        issued["source"],
        json!({ "kind": "issuer", "issuer": "letsencrypt" })
    );
    assert!(issued.get("issuer").is_none(), "{issued}");
}

#[tokio::test]
async fn a_command_is_run_with_its_exec_beside_the_machine() {
    let api = fake().await;
    let asked = Asked::parse(Call {
        area: "inside".to_owned(),
        operation: "exec".to_owned(),
        request: json!({ "machine": "m-1", "command": ["ls", "-l"], "cwd": "/" }),
    })
    .expect("exec is one the page may follow");

    let following = api
        .follow(asked, Some(&Token::new("t".to_owned())))
        .expect("exec can be followed");
    assert!(following.input.is_some());
    let mut written = following.opening.open().await.expect("exec opens");
    let first = written.next().await;

    assert_eq!(
        first,
        Some(Ok(json!({ "output": "bS0xIGxzIC1sIFNvbWUoIi8iKQ==" })))
    );
}
