mod common;

use std::net::SocketAddr;
use std::time::Duration;

use tonic::Code;
use virtax_control_api::cluster::cluster_client::ClusterClient;
use virtax_control_api::disk::disk_client::DiskClient;
use virtax_control_api::registry::registry_credential_client::RegistryCredentialClient;
use virtax_control_api::{PORT, cluster, disk, registry};
use virtax_machine::proto::{Described, Matching};
use virtax_program::testing::{Running, loopback, tcp};

#[tokio::test]
async fn credentials_are_made_listed_changed_and_removed_and_no_answer_holds_a_password() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let directory = tempfile::tempdir().unwrap();
        let address = loopback();
        let config = directory.path().join("control.toml");
        std::fs::write(
            &config,
            format!(
                r#"
                [common]
                controls = [{{ name = "ctl-0", at = "{address}" }}]
                kek = "kek"
                node_key = "node-key"

                [own]
                name = "ctl-0"
                at = "{address}"
                listen = "{address}"
                keep = "{keep}"
                "#,
                keep = directory.path().join("keep").display()
            ),
        )
        .unwrap();
        let mut running = Running::start(
            env!("CARGO_BIN_EXE_virtax-control"),
            &["--config", config.to_str().unwrap()],
        );
        let api = tcp(&mut running, SocketAddr::new(address.into(), PORT)).await;
        let proof = common::operator(&config).await;
        let mut nodes = ClusterClient::with_interceptor(api.clone(), proof.clone());
        while !nodes
            .nodes(cluster::NodesRequest {})
            .await
            .is_ok_and(|answer| answer.into_inner().leader.is_some())
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let mut credentials =
            RegistryCredentialClient::with_interceptor(api.clone(), proof.clone());
        let made = credentials
            .create(registry::CreateRequest {
                registry: String::from("ghcr.io"),
                username: String::from("laur"),
                password: Some(registry::create_request::Password::Text(String::from(
                    "hunter2-secret",
                ))),
                described: Some(Described {
                    name: Some(String::from("work")),
                    ..Default::default()
                }),
            })
            .await
            .unwrap()
            .into_inner();
        assert!(made.id.starts_with("rgc_"));
        let got = credentials
            .get(registry::GetRequest {
                credential: made.id.clone(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(got, made);
        let listed = credentials
            .list(registry::ListRequest {
                matching: Some(Matching {
                    name: Some(String::from("work")),
                    ..Default::default()
                }),
                registry: Some(String::from("GHCR.IO")),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(listed.credentials, std::slice::from_ref(&made));
        let none = credentials
            .list(registry::ListRequest {
                matching: None,
                registry: Some(String::from("docker.io")),
            })
            .await
            .unwrap()
            .into_inner();
        assert!(none.credentials.is_empty());
        let changed = credentials
            .update(registry::UpdateRequest {
                credential: made.id.clone(),
                username: Some(String::from("bot")),
                password: Some(registry::update_request::Password::Text(String::from(
                    "hunter3-secret",
                ))),
                described: None,
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(
            (changed.username.as_str(), changed.registry.as_str()),
            ("bot", "ghcr.io")
        );
        for shown in [
            format!("{made:?}"),
            format!("{got:?}"),
            format!("{listed:?}"),
            format!("{changed:?}"),
        ] {
            assert!(!shown.contains("hunter"), "{shown}");
        }
        let refused = DiskClient::with_interceptor(api.clone(), proof.clone())
            .from_image(disk::FromImageRequest {
                image: String::from("docker.io/library/alpine:3.21"),
                credential: Some(made.id.clone()),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(refused.code(), Code::InvalidArgument);
        let removed = credentials
            .remove(registry::RemoveRequest {
                credential: made.id.clone(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(removed.removed, made.id);
        let gone = credentials
            .get(registry::GetRequest {
                credential: made.id,
            })
            .await
            .unwrap_err();
        assert_eq!(gone.code(), Code::NotFound);
    })
    .await
    .expect("the test ends in time");
}
