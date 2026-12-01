//! The try guest service: it answers `virtax.echo.Echo/Say` with what it was
//! told of its machine and every moment it has been told of, on the socket init
//! names as its last argument.

use std::error::Error;
use std::sync::{Arc, Mutex};

use tokio::net::UnixListener;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{Request, Response, Status};
use virtax_services_try::proto::echo::Said;
use virtax_services_try::proto::echo::echo_server::{Echo, EchoServer};
use virtax_services_try::proto::init::guest_server::{Guest, GuestServer};
use virtax_services_try::proto::init::{
    ConfigureAnswer, ConfigureRequest, HookAnswer, HookRequest,
};

#[derive(Default)]
struct Heard {
    machine: String,
    config: String,
    moments: Vec<String>,
}

#[derive(Clone, Default)]
struct Service(Arc<Mutex<Heard>>);

impl Service {
    fn heard(&self) -> Result<std::sync::MutexGuard<'_, Heard>, Status> {
        self.0
            .lock()
            .map_err(|_| Status::internal("what the service heard is lost"))
    }
}

#[tonic::async_trait]
impl Guest for Service {
    async fn configure(
        &self,
        request: Request<ConfigureRequest>,
    ) -> Result<Response<ConfigureAnswer>, Status> {
        let request = request.into_inner();
        println!(
            "configured for machine {} with {:?}",
            request.machine, request.config
        );
        let mut heard = self.heard()?;
        heard.machine = request.machine;
        heard.config = request.config;
        Ok(Response::new(ConfigureAnswer { configured: true }))
    }

    async fn hook(&self, request: Request<HookRequest>) -> Result<Response<HookAnswer>, Status> {
        let moment = request.into_inner().moment().as_str_name().to_owned();
        println!("told {moment}");
        self.heard()?.moments.push(moment);
        Ok(Response::new(HookAnswer { done: true }))
    }
}

#[tonic::async_trait]
impl Echo for Service {
    async fn say(&self, request: Request<Said>) -> Result<Response<Said>, Status> {
        let said = request.into_inner().text;
        let heard = self.heard()?;
        let text = format!(
            "the try guest service of machine {} (config {}) says back {said:?}; told so far: [{}]\n",
            heard.machine,
            heard.config,
            heard.moments.join(", ")
        );
        Ok(Response::new(Said { text }))
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let socket = std::env::args()
        .next_back()
        .ok_or("init names the socket as the last argument")?;
    match std::fs::remove_file(&socket) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let listener = UnixListener::bind(&socket)?;
    println!("the try guest service listens on {socket}");
    let service = Service::default();
    tonic::transport::Server::builder()
        .add_service(GuestServer::new(service.clone()))
        .add_service(EchoServer::new(service))
        .serve_with_incoming(UnixListenerStream::new(listener))
        .await?;
    Ok(())
}
