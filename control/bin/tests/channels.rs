use std::net::SocketAddr;

use virtax_control_api::fs::fs_client::FsClient;
use virtax_control_api::inside::inside_client::InsideClient;
use virtax_control_api::machine::machine_client::MachineClient;
use virtax_control_api::{PORT, fs, inside, machine};
use virtax_program::testing::{Running, loopback, tcp, unimplemented};

#[tokio::test]
async fn answers_what_is_not_built_yet_unimplemented_and_stops() {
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
        &["--config", config.to_str().unwrap(), "--open"],
    );

    let api = tcp(&mut running, SocketAddr::new(address.into(), PORT)).await;

    let mut inside_api = InsideClient::new(api.clone());
    unimplemented(
        inside_api
            .exec(tokio_stream::iter(Vec::<inside::ExecRequest>::new()))
            .await,
    );
    unimplemented(
        inside_api
            .tunnel(tokio_stream::iter(Vec::<inside::TunnelRequest>::new()))
            .await,
    );
    unimplemented(inside_api.logs(inside::LogsRequest::default()).await);
    unimplemented(
        inside_api
            .call(tokio_stream::iter(Vec::<inside::CallRequest>::new()))
            .await,
    );
    unimplemented(
        inside_api
            .environment(inside::EnvironmentRequest::default())
            .await,
    );
    unimplemented(
        inside_api
            .services(inside::ServicesRequest::default())
            .await,
    );

    let mut fs_api = FsClient::new(api.clone());
    unimplemented(fs_api.read(fs::ReadRequest::default()).await);
    unimplemented(
        fs_api
            .write(tokio_stream::iter(Vec::<fs::WriteRequest>::new()))
            .await,
    );
    unimplemented(fs_api.stat(fs::StatRequest::default()).await);
    unimplemented(fs_api.list(fs::ListRequest::default()).await);
    unimplemented(fs_api.mkdir(fs::MkdirRequest::default()).await);
    unimplemented(fs_api.remove(fs::RemoveRequest::default()).await);
    unimplemented(fs_api.rename(fs::RenameRequest::default()).await);
    unimplemented(fs_api.realpath(fs::RealpathRequest::default()).await);

    let mut machines = MachineClient::new(api.clone());
    unimplemented(
        machines
            .console(tokio_stream::iter(Vec::<machine::ConsoleRequest>::new()))
            .await,
    );

    drop((inside_api, fs_api, machines));
    assert!(running.stop().await.success());
}
