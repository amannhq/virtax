mod common;

use std::net::Ipv4Addr;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use tonic::transport::Channel;
use virtax_control_api::certificate::certificate_client::CertificateClient;
use virtax_control_api::{PORT, certificate};
use virtax_program::testing::loopback;

const NAME: &str = "api.virtax.test";
/// How often control looks at its own names, with a margin.
const ROUND: Duration = Duration::from_secs(11);

/// The control node, stopped when the test ends however it ends.
struct Control(Child);

impl Drop for Control {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn configure(directory: &Path, address: Ipv4Addr) -> std::path::PathBuf {
    let config = directory.join("control.toml");
    std::fs::write(
        &config,
        format!(
            r#"
            [common]
            controls = [{{ name = "ctl-0", at = "{address}" }}]
            kek = "kek"
            node_key = "node-key"
            api = {{ hostname = "{NAME}", issuer = "own" }}

            [[common.issuers]]
            kind = "ca"
            name = "own"
            certificate = """{certificate}"""
            key = """{key}"""

            [own]
            name = "ctl-0"
            at = "{address}"
            listen = "{address}"
            keep = "{keep}"
            "#,
            certificate = include_str!("fixtures/certificate.pem"),
            key = include_str!("fixtures/key.pem"),
            keep = directory.join("keep").display()
        ),
    )
    .expect("the configuration is written");
    config
}

async fn api(address: Ipv4Addr) -> Channel {
    for _ in 0..300 {
        if let Ok(channel) = Channel::from_shared(format!("http://{address}:{PORT}"))
            .expect("an address")
            .connect()
            .await
        {
            return channel;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the control node never listened");
}

/// The ids of the certificates for the own name, as the API lists them.
async fn certificates(api: &Channel, proof: &virtax_control_api::proof::Proof) -> Vec<String> {
    let listed = CertificateClient::with_interceptor(api.clone(), proof.clone())
        .list(certificate::ListRequest::default())
        .await
        .expect("the certificates are listed")
        .into_inner();
    listed
        .certificates
        .into_iter()
        .filter(|known| known.hostnames == [NAME])
        .map(|known| known.id)
        .collect()
}

/// The cluster's own names are kept once: a control node that finds them as
/// it wants them proposes nothing more, and the certificate it chose for one
/// stays that name's.
#[tokio::test]
async fn the_clusters_own_name_is_set_once_and_keeps_its_certificate() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let directory = tempfile::tempdir().expect("a directory");
        let address = loopback();
        let config = configure(directory.path(), address);
        let log = directory.path().join("control.log");
        let out = std::fs::File::create(&log).expect("a log");
        let _control = Control(
            Command::new(env!("CARGO_BIN_EXE_virtax-control"))
                .args(["--config", config.to_str().expect("a path")])
                .env("VIRTAX_LOG", "info")
                .stdout(out.try_clone().expect("the log twice"))
                .stderr(out)
                .stdin(Stdio::null())
                .spawn()
                .expect("the control node starts"),
        );
        let api = api(address).await;
        let proof = common::operator(&config).await;
        let first = loop {
            let found = certificates(&api, &proof).await;
            if !found.is_empty() {
                break found;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        };
        assert_eq!(first.len(), 1, "one certificate for the name: {first:?}");
        tokio::time::sleep(ROUND * 2).await;
        assert_eq!(
            certificates(&api, &proof).await,
            first,
            "the name keeps its certificate round after round"
        );
        let said = std::fs::read_to_string(&log).expect("the log is read");
        assert_eq!(
            said.matches("the cluster's own names are kept").count(),
            1,
            "the names are proposed once, not every round: {said}"
        );
    })
    .await
    .expect("the test ends in time");
}
