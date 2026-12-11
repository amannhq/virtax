#![allow(clippy::unwrap_used, clippy::expect_used)]

mod fake;

use fake::{Fake, failure};
use prost::Message;
use tonic::Code;
use virtax::{EnvValue, Error, Hook, Missing, SecretRef};
use virtax_client::api::{guest_service as guest_api, host_service as host_api};
use virtax_cluster_proto as c;
use virtax_machine::proto as model;

fn guest() -> c::GuestService {
    c::GuestService {
        name: "metrics".into(),
        image: "registry.virtax.example/metrics:1".into(),
        command: vec!["/metrics".into()],
        hooks: vec![
            c::Hook::BeforeCapture.into(),
            c::Hook::AfterStartFromPoint.into(),
            c::Hook::AfterWake.into(),
        ],
        keeps: Some("/var/lib/metrics".into()),
    }
}

fn host() -> c::HostService {
    c::HostService {
        name: "metadata".into(),
        at: "169.254.169.254".into(),
        image: "registry.virtax.example/metadata:1".into(),
        command: vec!["/metadata".into()],
        args: vec!["--quiet".into()],
        config: Some(r#"{"region":"eu"}"#.into()),
        variables: [
            (
                "MODE".to_owned(),
                c::host_service::Variable {
                    value: Some(c::host_service::variable::Value::Text("strict".into())),
                },
            ),
            (
                "TOKEN".to_owned(),
                c::host_service::Variable {
                    value: Some(c::host_service::variable::Value::Secret(model::SecretRef {
                        store: "sto_1".into(),
                        name: "token".into(),
                    })),
                },
            ),
        ]
        .into(),
    }
}

#[tokio::test]
async fn services_ask_by_name_and_each_call_is_one_call() {
    let (fake, client) = Fake::start().await;
    client.guest_services().get("metrics").await.unwrap();
    client.guest_services().list().await.unwrap();
    client.host_services().get("metadata").await.unwrap();
    client.host_services().list().await.unwrap();
    assert_eq!(
        fake.methods(),
        [
            "GuestService.Get",
            "GuestService.List",
            "HostService.Get",
            "HostService.List"
        ]
    );
    let [guest] = fake
        .asked::<guest_api::GetRequest>("GuestService.Get")
        .try_into()
        .unwrap();
    assert_eq!(guest.service, "metrics");
    let [host] = fake
        .asked::<host_api::GetRequest>("HostService.Get")
        .try_into()
        .unwrap();
    assert_eq!(host.service, "metadata");
}

#[tokio::test]
async fn services_read_back_as_the_configuration_has_them() {
    let (fake, client) = Fake::start().await;
    fake.answer("GuestService.Get", &guest());
    let read = client.guest_services().get("metrics").await.unwrap();
    assert_eq!(read.name, "metrics");
    assert_eq!(read.image, "registry.virtax.example/metrics:1");
    assert_eq!(read.command, ["/metrics"]);
    assert_eq!(
        read.hooks,
        [
            Hook::BeforeCapture,
            Hook::AfterStartFromPoint,
            Hook::AfterWake
        ]
    );
    assert_eq!(
        read.hooks
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["before-capture", "after-start-from-point", "after-wake"]
    );
    assert_eq!(read.keeps.as_deref(), Some("/var/lib/metrics"));

    fake.answer(
        "GuestService.List",
        &guest_api::ListAnswer {
            guest_services: vec![
                guest(),
                c::GuestService {
                    hooks: Vec::new(),
                    keeps: None,
                    ..guest()
                },
            ],
        },
    );
    let listed = client.guest_services().list().await.unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed[1].hooks.is_empty() && listed[1].keeps.is_none());

    fake.answer("HostService.Get", &host());
    let read = client.host_services().get("metadata").await.unwrap();
    assert_eq!(read.name, "metadata");
    assert_eq!(read.at, "169.254.169.254");
    assert_eq!(read.command, ["/metadata"]);
    assert_eq!(read.args, ["--quiet"]);
    assert_eq!(read.config.as_deref(), Some(r#"{"region":"eu"}"#));
    assert_eq!(
        read.variables.get("MODE"),
        Some(&EnvValue::Text("strict".into()))
    );
    assert_eq!(
        read.variables.get("TOKEN"),
        Some(&EnvValue::Secret(SecretRef::new("sto_1", "token")))
    );
    fake.answer(
        "HostService.List",
        &host_api::ListAnswer {
            host_services: vec![host()],
        },
    );
    assert_eq!(client.host_services().list().await.unwrap(), [read]);
}

#[tokio::test]
async fn a_service_the_configuration_lacks_comes_as_missing_with_its_name() {
    let (fake, client) = Fake::start().await;
    fake.fail(
        "GuestService.Get",
        failure(
            Code::NotFound,
            "the configuration has no such guest service",
            "virtax.cluster.NoSuchGuestService",
            c::NoSuchGuestService {
                service: "nope".into(),
            }
            .encode_to_vec(),
        ),
    );
    let error = client.guest_services().get("nope").await.unwrap_err();
    assert!(
        matches!(&error, Error::Missing(Missing::NoSuchGuestService { service }) if service == "nope"),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "the configuration has no such guest service (service nope)"
    );

    fake.fail(
        "HostService.Get",
        failure(
            Code::NotFound,
            "the configuration has no such host service",
            "virtax.cluster.NoSuchHostService",
            c::NoSuchHostService {
                service: "gone".into(),
            }
            .encode_to_vec(),
        ),
    );
    let error = client.host_services().get("gone").await.unwrap_err();
    assert!(
        matches!(&error, Error::Missing(Missing::NoSuchHostService { service }) if service == "gone"),
        "{error:?}"
    );
}

#[cfg(feature = "serde")]
#[tokio::test]
async fn services_are_the_same_json_as_the_apis() {
    let (fake, client) = Fake::start().await;
    fake.answer("GuestService.Get", &guest());
    let sdk = serde_json::to_value(client.guest_services().get("metrics").await.unwrap()).unwrap();
    let wire = virtax_client::shape::answer(&guest(), "virtax.cluster.GuestService");
    assert_eq!(sdk, wire, "\n sdk: {sdk}\nwire: {wire}");
    fake.answer("HostService.Get", &host());
    let sdk = serde_json::to_value(client.host_services().get("metadata").await.unwrap()).unwrap();
    let wire = virtax_client::shape::answer(&host(), "virtax.cluster.HostService");
    assert_eq!(sdk, wire, "\n sdk: {sdk}\nwire: {wire}");
}
