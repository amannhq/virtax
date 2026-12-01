use std::path::PathBuf;

use tokio_stream::{Stream, StreamExt};
use tonic::{Request, Response, Status, Streaming};
use virtax_vmm as vmm;

use crate::names::MachineId;
use crate::proto::reach_server::{Reach, ReachServer};
use crate::proto::{CallRequest, Chunk, ConsoleRequest, NoSuchMachine};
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
        "virtax.worker.NoSuchMachine",
        &NoSuchMachine {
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

async fn first<T: Default>(stream: &mut Streaming<T>) -> Result<T, Status> {
    stream
        .message()
        .await?
        .ok_or_else(|| Status::invalid_argument("the first message names the machine"))
}

#[tonic::async_trait]
impl Reach for Reached {
    async fn console(
        &self,
        request: Request<Streaming<ConsoleRequest>>,
    ) -> Result<Response<Chunks>, Status> {
        let mut typed = request.into_inner();
        let opening = first(&mut typed).await?;
        let mut orders = self.orders(&opening.machine)?;
        let typed = tokio_stream::iter(opening.typed.map(Ok))
            .chain(typed.map(|message| message.map(|message| message.typed.unwrap_or_default())))
            .map_while(Result::ok)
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
        let opening = first(&mut said).await?;
        let mut orders = self.orders(&opening.machine)?;
        let opened = vmm::CallRequest {
            method: opening.method,
            said: opening
                .said
                .map(|chunk| vmm::Characters { bytes: chunk.bytes }),
        };
        let rest = said.map_while(Result::ok).map(|message| vmm::CallRequest {
            method: String::new(),
            said: Some(vmm::Characters {
                bytes: message.said.unwrap_or_default().bytes,
            }),
        });
        let said = tokio_stream::iter([opened]).chain(rest);
        let answer = orders.call(said).await?.into_inner();
        Ok(Response::new(chunks(answer)))
    }
}
