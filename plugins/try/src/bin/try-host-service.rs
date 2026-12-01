//! The try host service: on port 80 of the address its worker gives it with
//! `--listen=`, it answers every request with what the worker says of the
//! machine that calls (`hosted.whoIs`). With `?say=TEXT` it also calls that
//! machine's try guest service through the worker (`hosted.call`) and adds
//! its answer.

use std::convert::Infallible;
use std::error::Error;
use std::net::{IpAddr, SocketAddr};

use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use prost::Message;
use tokio::net::TcpListener;
use tonic::transport::Channel;
use virtax_services_try::proto::cluster::hosted_client::HostedClient;
use virtax_services_try::proto::cluster::{
    HostedCallRequest, HostedCallStart, HostedChunk, WhoIsRequest, hosted_call_request,
};
use virtax_services_try::proto::echo::Said;

const PORT: u16 = 80;
const GUEST_SERVICE: &str = "try-echo";
const SAY: &str = "/virtax.echo.Echo/Say";

struct Flags {
    listen: IpAddr,
    config: String,
    worker: String,
}

fn flags() -> Result<Flags, Box<dyn Error>> {
    let mut listen = None;
    let mut config = None;
    let mut worker = None;
    for argument in std::env::args().skip(1) {
        if let Some(at) = argument.strip_prefix("--listen=") {
            listen = Some(at.parse()?);
        } else if let Some(path) = argument.strip_prefix("--config=") {
            config = Some(path.to_owned());
        } else if let Some(path) = argument.strip_prefix("--worker=") {
            worker = Some(path.to_owned());
        }
    }
    Ok(Flags {
        listen: listen.ok_or("no --listen=")?,
        config: config.ok_or("no --config=")?,
        worker: worker.ok_or("no --worker=")?,
    })
}

async fn who_is(worker: &mut HostedClient<Channel>, caller: IpAddr) -> String {
    match worker
        .who_is(WhoIsRequest {
            address: caller.to_canonical().to_string(),
        })
        .await
    {
        Ok(placed) => {
            let placed = placed.into_inner();
            format!("you are machine {} ({:?})", placed.id, placed.name)
        }
        Err(status) => format!("the worker does not know you: {}", status.message()),
    }
}

async fn said_by_its_guest_service(
    worker: &mut HostedClient<Channel>,
    caller: IpAddr,
    text: &str,
) -> String {
    let placed = match worker
        .who_is(WhoIsRequest {
            address: caller.to_canonical().to_string(),
        })
        .await
    {
        Ok(placed) => placed.into_inner(),
        Err(status) => return status.message().to_owned(),
    };
    let start = HostedCallRequest {
        request: Some(hosted_call_request::Request::Start(HostedCallStart {
            machine: placed.id,
            service: GUEST_SERVICE.to_owned(),
            method: SAY.to_owned(),
        })),
    };
    let said = HostedCallRequest {
        request: Some(hosted_call_request::Request::Chunk(HostedChunk {
            bytes: Said {
                text: text.to_owned(),
            }
            .encode_to_vec(),
        })),
    };
    let answered = match worker.call(tokio_stream::iter([start, said])).await {
        Ok(answered) => answered.into_inner(),
        Err(status) => return format!("the call failed: {}", status.message()),
    };
    let mut answered = answered;
    let mut bytes = Vec::new();
    loop {
        match answered.message().await {
            Ok(Some(chunk)) => bytes.extend(chunk.bytes),
            Ok(None) => break,
            Err(status) => return format!("the call failed: {}", status.message()),
        }
    }
    Said::decode(bytes.as_slice()).map_or_else(
        |error| format!("the answer is no Said: {error}"),
        |said| said.text,
    )
}

fn asked_to_say(request: &Request<Incoming>) -> Option<String> {
    request
        .uri()
        .query()?
        .split('&')
        .find_map(|pair| pair.strip_prefix("say="))
        .map(|text| text.replace('+', " "))
}

async fn answer(
    request: Request<Incoming>,
    caller: SocketAddr,
    mut worker: HostedClient<Channel>,
    config: String,
) -> Response<Full<Bytes>> {
    let mut text = format!(
        "the try host service (config {config}) is called from {}: {}\n",
        caller.ip().to_canonical(),
        who_is(&mut worker, caller.ip()).await
    );
    if let Some(say) = asked_to_say(&request) {
        text.push_str(&said_by_its_guest_service(&mut worker, caller.ip(), &say).await);
    }
    Response::new(Full::new(Bytes::from(text)))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let flags = flags()?;
    let config = std::fs::read_to_string(&flags.config)?.trim().to_owned();
    let worker = HostedClient::new(virtax_program::unix_channel(flags.worker));
    let listener = TcpListener::bind((flags.listen, PORT)).await?;
    println!("the try host service listens on {}:{PORT}", flags.listen);
    loop {
        let (stream, caller) = listener.accept().await?;
        let (worker, config) = (worker.clone(), config.clone());
        tokio::spawn(async move {
            let service = hyper::service::service_fn(move |request| {
                let (worker, config) = (worker.clone(), config.clone());
                async move { Ok::<_, Infallible>(answer(request, caller, worker, config).await) }
            });
            if let Err(error) = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                eprintln!("a connection from {caller} ended: {error}");
            }
        });
    }
}
