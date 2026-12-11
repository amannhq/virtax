#![allow(clippy::unwrap_used, clippy::expect_used)]

mod fake;

use std::error::Error as _;

use fake::{Fake, failure};
use prost::Message;
use tonic::Code;
use virtax::{Conflict, Error, Exhausted, Invalid, Limited, MachineId, Missing, Ports, Transport};
use virtax_client::api::gateway as api;
use virtax_cluster_proto as c;
use virtax_machine::proto as model;

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIItzvmlY9NWBDhOylN/2CYJ2xtsX/BAlFi7eLQaXgMzf";

fn at() -> Option<prost_types::Timestamp> {
    Some(prost_types::Timestamp {
        seconds: 1_796_000_592,
        nanos: 0,
    })
}

fn key() -> c::SshKey {
    c::SshKey {
        id: "ssk_1".into(),
        key: KEY.into(),
        fingerprint: "SHA256:abc".into(),
        users: vec!["root".into()],
        name: "laptop".into(),
        labels: [("a".to_owned(), "b".to_owned())].into(),
        tags: vec!["t".into()],
        made: at(),
    }
}

fn gateway() -> c::Gateway {
    c::Gateway {
        id: "gtw_1".into(),
        range: "public".into(),
        address: "198.51.100.7".into(),
        port: 2222,
        held: "ingress-1".into(),
        to: Some("mch_1".into()),
        from: vec!["192.0.2.0/24".into()],
        host_key: Some(c::gateway::HostKey {
            key: KEY.into(),
            fingerprint: "SHA256:host".into(),
        }),
        keys: vec![key()],
        name: "ssh".into(),
        labels: [("a".to_owned(), "b".to_owned())].into(),
        tags: vec!["t".into()],
        made: at(),
    }
}

#[tokio::test]
async fn gateways_send_what_their_builders_were_given() {
    let (fake, client) = Fake::start().await;
    client
        .gateways()
        .create("public")
        .to("mch_1")
        .address("198.51.100.7")
        .port(Ports::Span(2200, 2299))
        .from(["192.0.2.0/24"])
        .key(KEY, ["root"], Some("laptop".to_owned()))
        .key(KEY, Vec::<String>::new(), None)
        .name("ssh")
        .await
        .unwrap();
    let [create] = fake
        .asked::<api::CreateRequest>("Gateway.Create")
        .try_into()
        .unwrap();
    assert_eq!(
        create,
        api::CreateRequest {
            range: "public".into(),
            address: Some("198.51.100.7".into()),
            port: Some(model::PortOrRange {
                port_or_range: Some(model::port_or_range::PortOrRange::Ports(model::PortRange {
                    from: 2200,
                    to: 2299
                })),
            }),
            to: Some("mch_1".into()),
            from: Some(model::AddressBlocks {
                blocks: vec!["192.0.2.0/24".into()]
            }),
            keys: vec![
                api::GatewayKey {
                    key: KEY.into(),
                    users: vec!["root".into()],
                    name: Some("laptop".into()),
                },
                api::GatewayKey {
                    key: KEY.into(),
                    users: Vec::new(),
                    name: None,
                },
            ],
            described: Some(model::Described {
                name: Some("ssh".into()),
                ..Default::default()
            }),
        }
    );

    client
        .gateways()
        .create("public")
        .port(Ports::One(22))
        .await
        .unwrap();
    let [_, bare] = fake
        .asked::<api::CreateRequest>("Gateway.Create")
        .try_into()
        .unwrap();
    assert_eq!(
        bare,
        api::CreateRequest {
            range: "public".into(),
            port: Some(model::PortOrRange {
                port_or_range: Some(model::port_or_range::PortOrRange::Port(22)),
            }),
            ..Default::default()
        },
        "what is not given is left out"
    );

    client
        .gateways()
        .list()
        .range("public")
        .machine("mch_2")
        .name("ssh")
        .await
        .unwrap();
    let [list] = fake
        .asked::<api::ListRequest>("Gateway.List")
        .try_into()
        .unwrap();
    assert_eq!(
        (list.range.as_deref(), list.machine.as_deref()),
        (Some("public"), Some("mch_2"))
    );
    assert_eq!(list.matching.unwrap().name.as_deref(), Some("ssh"));

    let gateway = client.gateway("gtw_1");
    gateway.get().await.unwrap();
    gateway.update().name("other").await.unwrap();
    gateway.update().label("team", "edge").await.unwrap();
    gateway.update().tag("ssh").await.unwrap();
    gateway.point(Some(MachineId::from("mch_2"))).await.unwrap();
    gateway.point(None).await.unwrap();
    gateway.allow(["198.51.100.0/24"]).await.unwrap();
    gateway.allow(Vec::<String>::new()).await.unwrap();
    gateway
        .authorize(KEY)
        .users(["root", "deploy"])
        .name("ci")
        .await
        .unwrap();
    gateway.revoke("ssk_1").await.unwrap();
    gateway.remove().await.unwrap();

    let [get] = fake
        .asked::<api::GetRequest>("Gateway.Get")
        .try_into()
        .unwrap();
    assert_eq!(get.gateway, "gtw_1");
    let updates = fake.asked::<api::UpdateRequest>("Gateway.Update");
    let described =
        |name: Option<&str>, labels: Option<(&str, &str)>, tags: Option<&str>| api::UpdateRequest {
            gateway: "gtw_1".into(),
            described: Some(model::Described {
                name: name.map(str::to_owned),
                labels: labels.map(|(key, value)| model::Labels {
                    labels: [(key.to_owned(), value.to_owned())].into(),
                }),
                tags: tags.map(|tag| model::Tags {
                    tags: vec![tag.to_owned()],
                }),
            }),
        };
    assert_eq!(
        updates,
        [
            described(Some("other"), None, None),
            described(None, Some(("team", "edge")), None),
            described(None, None, Some("ssh")),
        ],
        "an update sends only what it changes: labels and tags left out are kept, not cleared"
    );
    let [to, nowhere] = fake
        .asked::<api::PointRequest>("Gateway.Point")
        .try_into()
        .unwrap();
    assert_eq!(to.to.as_deref(), Some("mch_2"));
    assert_eq!(nowhere.to, None, "no machine: clients land nowhere");
    let [allow, everyone] = fake
        .asked::<api::AllowRequest>("Gateway.Allow")
        .try_into()
        .unwrap();
    assert_eq!(allow.from.unwrap().blocks, ["198.51.100.0/24"]);
    assert!(everyone.from.is_none(), "no blocks is everyone");
    let [authorize] = fake
        .asked::<api::AuthorizeRequest>("Gateway.Authorize")
        .try_into()
        .unwrap();
    assert_eq!(
        authorize,
        api::AuthorizeRequest {
            gateway: "gtw_1".into(),
            key: KEY.into(),
            users: vec!["root".into(), "deploy".into()],
            described: Some(model::Described {
                name: Some("ci".into()),
                ..Default::default()
            }),
        }
    );
    let [revoke] = fake
        .asked::<api::RevokeRequest>("Gateway.Revoke")
        .try_into()
        .unwrap();
    assert_eq!(
        (revoke.gateway.as_str(), revoke.key.as_str()),
        ("gtw_1", "ssk_1")
    );
    let [remove] = fake
        .asked::<api::RemoveRequest>("Gateway.Remove")
        .try_into()
        .unwrap();
    assert_eq!(remove.gateway, "gtw_1");
}

#[tokio::test]
async fn each_gateway_call_is_one_call() {
    let (fake, client) = Fake::start().await;
    client.gateways().list().await.unwrap();
    client.gateway("gtw_1").get().await.unwrap();
    client.gateway("gtw_1").revoke("ssk_1").await.unwrap();
    assert_eq!(
        fake.methods(),
        ["Gateway.List", "Gateway.Get", "Gateway.Revoke"]
    );
}

#[tokio::test]
async fn a_gateway_reads_back_as_the_cluster_answered_it() {
    let (fake, client) = Fake::start().await;
    fake.answer("Gateway.Get", &gateway());
    let read = client.gateway("gtw_1").get().await.unwrap();
    assert_eq!(read.id.as_str(), "gtw_1");
    assert_eq!(read.range.as_str(), "public");
    assert_eq!(read.address, "198.51.100.7");
    assert_eq!(read.port, 2222);
    assert_eq!(read.held.as_str(), "ingress-1");
    assert_eq!(read.to.as_ref().map(MachineId::as_str), Some("mch_1"));
    assert_eq!(read.from, ["192.0.2.0/24"]);
    assert_eq!(
        (
            read.host_key.key.as_str(),
            read.host_key.fingerprint.as_str()
        ),
        (KEY, "SHA256:host")
    );
    let [one] = read.keys.as_slice() else {
        panic!("{:?}", read.keys)
    };
    assert_eq!(
        (one.id.as_str(), one.key.as_str(), one.fingerprint.as_str()),
        ("ssk_1", KEY, "SHA256:abc")
    );
    assert_eq!(one.users, ["root"]);
    assert_eq!(one.name, "laptop");
    assert!(one.made.is_some());
    assert_eq!(read.name, "ssh");

    fake.answer("Gateway.Authorize", &key());
    let authorized = client.gateway("gtw_1").authorize(KEY).await.unwrap();
    assert_eq!(authorized, one.clone());

    fake.answer(
        "Gateway.Revoke",
        &api::RevokeAnswer {
            revoked: "ssk_1".into(),
        },
    );
    assert_eq!(
        client
            .gateway("gtw_1")
            .revoke("ssk_1")
            .await
            .unwrap()
            .as_str(),
        "ssk_1"
    );
    fake.answer(
        "Gateway.Remove",
        &api::RemoveAnswer {
            removed: "gtw_1".into(),
        },
    );
    assert_eq!(
        client.gateway("gtw_1").remove().await.unwrap().as_str(),
        "gtw_1"
    );

    let nowhere = c::Gateway {
        to: None,
        from: Vec::new(),
        keys: Vec::new(),
        ..gateway()
    };
    fake.answer(
        "Gateway.List",
        &api::ListAnswer {
            gateways: vec![gateway(), nowhere],
        },
    );
    let listed = client.gateways().list().await.unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].to, None);
    assert!(listed[1].keys.is_empty() && listed[1].from.is_empty());
}

#[tokio::test]
async fn a_gateway_answered_with_a_port_past_65535_fails_the_call() {
    let (fake, client) = Fake::start().await;
    fake.answer(
        "Gateway.Get",
        &c::Gateway {
            port: 65536,
            ..gateway()
        },
    );
    let error = client.gateway("gtw_1").get().await.unwrap_err();
    assert!(
        matches!(error, Error::Transport(Transport::Broken { .. })),
        "{error:?}"
    );
    assert_eq!(
        error.source().unwrap().to_string(),
        "the answer holds 65536 as port, which is no port"
    );
}

#[tokio::test]
async fn a_gateways_failures_come_as_their_class_with_their_fields() {
    let (fake, client) = Fake::start().await;
    let over = model::OverLimit {
        what: model::over_limit::What::From.into(),
    };
    fake.fail(
        "Gateway.Allow",
        failure(
            Code::InvalidArgument,
            "a name, a label or a tag is longer than it may be, or there are too many of something",
            "virtax.machine.OverLimit",
            over.encode_to_vec(),
        ),
    );
    let blocks: Vec<String> = (0..17).map(|at| format!("192.0.2.{at}")).collect();
    let error = client.gateway("gtw_1").allow(blocks).await.unwrap_err();
    assert!(
        matches!(
            error,
            Error::Invalid(Invalid::OverLimit {
                what: Limited::From,
                ..
            })
        ),
        "{error:?}"
    );

    fake.fail(
        "Gateway.Create",
        failure(
            Code::ResourceExhausted,
            "no port is free",
            "virtax.cluster.NoFreePort",
            c::NoFreePort {
                address: Some("198.51.100.7".into()),
            }
            .encode_to_vec(),
        ),
    );
    let error = client.gateways().create("public").await.unwrap_err();
    assert!(
        matches!(error, Error::Exhausted(Exhausted::NoFreePort { .. })),
        "{error:?}"
    );

    fake.fail(
        "Gateway.Point",
        failure(
            Code::NotFound,
            "no such machine",
            "virtax.machine.NoSuchMachine",
            model::NoSuchMachine {
                machine: "mch_9".into(),
            }
            .encode_to_vec(),
        ),
    );
    let error = client
        .gateway("gtw_1")
        .point(Some("mch_9".into()))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, Error::Missing(Missing::NoSuchMachine { machine }) if machine.as_str() == "mch_9"),
        "{error:?}"
    );
}

#[cfg(feature = "serde")]
#[tokio::test]
async fn a_gateway_and_a_key_are_the_same_json_as_the_apis() {
    let (fake, client) = Fake::start().await;
    let same = |sdk: serde_json::Value, wire: &dyn Fn() -> serde_json::Value| {
        let shaped = wire();
        assert_eq!(sdk, shaped, "\n sdk: {sdk}\nwire: {shaped}");
    };
    for one in [
        gateway(),
        c::Gateway {
            to: None,
            from: Vec::new(),
            keys: Vec::new(),
            made: None,
            ..gateway()
        },
    ] {
        fake.answer("Gateway.Get", &one);
        let read = client.gateway("gtw_1").get().await.unwrap();
        same(serde_json::to_value(&read).unwrap(), &|| {
            virtax_client::shape::answer(&one, "virtax.cluster.Gateway")
        });
    }
    fake.answer("Gateway.Authorize", &key());
    let authorized = client.gateway("gtw_1").authorize(KEY).await.unwrap();
    same(serde_json::to_value(&authorized).unwrap(), &|| {
        virtax_client::shape::answer(&key(), "virtax.cluster.SshKey")
    });
}

#[tokio::test]
async fn no_gateway_no_key_and_a_key_twice_come_typed_with_their_fields() {
    let (fake, client) = Fake::start().await;
    fake.fail(
        "Gateway.Get",
        failure(
            Code::NotFound,
            "no such gateway",
            "virtax.cluster.NoSuchGateway",
            c::NoSuchGateway {
                gateway: "gtw_9".into(),
            }
            .encode_to_vec(),
        ),
    );
    let error = client.gateway("gtw_9").get().await.unwrap_err();
    assert!(
        matches!(&error, Error::Missing(Missing::NoSuchGateway { gateway }) if gateway.as_str() == "gtw_9"),
        "{error:?}"
    );
    assert_eq!(error.to_string(), "no such gateway (gateway gtw_9)");

    fake.fail(
        "Gateway.Revoke",
        failure(
            Code::NotFound,
            "the gateway has no such key",
            "virtax.cluster.NoSuchSshKey",
            c::NoSuchSshKey {
                key: "ssk_9".into(),
            }
            .encode_to_vec(),
        ),
    );
    let error = client.gateway("gtw_1").revoke("ssk_9").await.unwrap_err();
    assert!(
        matches!(&error, Error::Missing(Missing::NoSuchSshKey { key }) if key.as_str() == "ssk_9"),
        "{error:?}"
    );
    assert_eq!(error.to_string(), "the gateway has no such key (key ssk_9)");

    fake.fail(
        "Gateway.Authorize",
        failure(
            Code::FailedPrecondition,
            "the gateway has this key already",
            "virtax.cluster.KeyTwice",
            c::KeyTwice {
                key: "ssk_1".into(),
            }
            .encode_to_vec(),
        ),
    );
    let error = client.gateway("gtw_1").authorize(KEY).await.unwrap_err();
    assert!(
        matches!(&error, Error::Conflict(Conflict::KeyTwice { key }) if key.as_str() == "ssk_1"),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "the gateway has this key already (key ssk_1)"
    );

    #[cfg(feature = "serde")]
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        serde_json::json!({
            "failure": "conflict",
            "reason": "the gateway has this key already",
            "key": "ssk_1"
        })
    );
}
