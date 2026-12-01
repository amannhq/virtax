use std::net::SocketAddr;
use std::process::Command;

use tonic::Code;
use virtax_control_api::PORT;
use virtax_control_api::access::access_client::AccessClient;
use virtax_control_api::access::{self, me_answer};
use virtax_control_api::proof::Proof;
use virtax_program::testing::{Running, loopback, tcp};

#[tokio::test]
async fn the_operator_makes_a_key_with_the_configuration_alone() {
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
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
        let program = env!("CARGO_BIN_EXE_virtax-control");
        let mut running = Running::start(program, &["--config", config.to_str().unwrap()]);
        let api = tcp(&mut running, SocketAddr::new(address.into(), PORT)).await;

        let refused = AccessClient::new(api.clone())
            .me(access::MeRequest {})
            .await
            .unwrap_err();
        assert_eq!(refused.code(), Code::PermissionDenied);

        let made = loop {
            let made = Command::new(program)
                .args(["key", "--config", config.to_str().unwrap(), "--name", "run"])
                .output()
                .unwrap();
            if made.status.success() {
                break made;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        };
        let secret = String::from_utf8(made.stdout).unwrap();
        let secret = secret.trim_end();
        assert!(secret.starts_with("vxk_"));

        let me = AccessClient::with_interceptor(api.clone(), Proof::new(secret).unwrap())
            .me(access::MeRequest {})
            .await
            .unwrap()
            .into_inner();
        assert_eq!(me.person.unwrap().id, "operator");
        assert!(matches!(me.with, Some(me_answer::With::Key(_))));

        drop(api);
        assert!(running.stop().await.success());
    })
    .await
    .expect("the test finishes within two minutes");
}
