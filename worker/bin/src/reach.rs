use std::path::PathBuf;

use tokio_stream::{Stream, StreamExt};
use tonic::{Request, Response, Status, Streaming};
use virtax_vmm as vmm;

use crate::names::MachineId;
use crate::proto::reach_server::{Reach, ReachServer};
use crate::proto::{
    CallRequest, CallStart, Chunk, ConsoleRequest, ConsoleStart, call_request, console_request,
};
use crate::work::Sockets;

pub struct Reached {
    sockets: Sockets,
}

pub fn reach(sockets: Sockets) -> ReachServer<Reached> {
    ReachServer::new(Reached { sockets })
}

type Chunks = std::pin::Pin<Box<dyn Stream<Item = Result<Chunk, Status>> + Send>>;

fn no_such_machine(machine: &str) -> Status {
    virtax_program::failure(
        tonic::Code::NotFound,
        "no such machine",
        "virtax.machine.NoSuchMachine",
        &virtax_machine::proto::NoSuchMachine {
            machine: machine.to_owned(),
        },
    )
}

impl Reached {
    fn socket(&self, machine: &str) -> Result<PathBuf, Status> {
        self.sockets
            .read()
            .expect("the sockets are not poisoned")
            .get(&MachineId::from(machine))
            .cloned()
            .ok_or_else(|| no_such_machine(machine))
    }

    fn orders(
        &self,
        machine: &str,
    ) -> Result<vmm::vmm_client::VmmClient<tonic::transport::Channel>, Status> {
        Ok(vmm::vmm_client::VmmClient::new(
            virtax_program::unix_channel(self.socket(machine)?),
        ))
    }
}

fn chunks(answer: Streaming<vmm::Characters>) -> Chunks {
    Box::pin(answer.map(|characters| {
        characters.map(|characters| Chunk {
            bytes: characters.bytes,
        })
    }))
}

fn started<T>(first: Option<T>) -> Result<T, Status> {
    first.ok_or_else(|| Status::invalid_argument("the first message of a request is its start"))
}

#[tonic::async_trait]
impl Reach for Reached {
    async fn console(
        &self,
        request: Request<Streaming<ConsoleRequest>>,
    ) -> Result<Response<Chunks>, Status> {
        let mut typed = request.into_inner();
        let ConsoleStart { machine } = started(match typed.message().await? {
            Some(ConsoleRequest {
                request: Some(console_request::Request::Start(start)),
            }) => Some(start),
            _ => None,
        })?;
        let mut orders = self.orders(&machine)?;
        let typed = typed
            .map_while(Result::ok)
            .filter_map(|message| match message.request {
                Some(console_request::Request::Chunk(chunk)) => Some(chunk),
                Some(console_request::Request::Start(_)) | None => None,
            })
            .map(|chunk| vmm::ConsoleRequest {
                typed: Some(vmm::Characters { bytes: chunk.bytes }),
            });
        let answer = orders.console(typed).await?.into_inner();
        Ok(Response::new(chunks(answer)))
    }

    async fn call(
        &self,
        request: Request<Streaming<CallRequest>>,
    ) -> Result<Response<Chunks>, Status> {
        let mut said = request.into_inner();
        let CallStart { machine, method } = started(match said.message().await? {
            Some(CallRequest {
                request: Some(call_request::Request::Start(start)),
            }) => Some(start),
            _ => None,
        })?;
        let mut orders = self.orders(&machine)?;
        let opened = vmm::CallRequest { method, said: None };
        let rest = said
            .map_while(Result::ok)
            .filter_map(|message| match message.request {
                Some(call_request::Request::Chunk(chunk)) => Some(vmm::CallRequest {
                    method: String::new(),
                    said: Some(vmm::Characters { bytes: chunk.bytes }),
                }),
                Some(call_request::Request::Start(_)) | None => None,
            });
        let said = tokio_stream::iter([opened]).chain(rest);
        let answer = orders.call(said).await?.into_inner();
        Ok(Response::new(chunks(answer)))
    }
}
