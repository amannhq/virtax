use std::pin::Pin;

use prost::Message;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::{Stream, StreamExt};
use tonic::service::interceptor::InterceptedService;
use tonic::transport::Channel;
use tonic::{Code, Status};
use virtax_cluster::proof::{Carry, NodeProof};
use virtax_cluster::proto::learner;
use virtax_control_api::inside::Unreachable;
use virtax_machine::proto::{Kind, NoInit, Phase, WrongPhase};

use crate::api::Api;
use crate::failure;
use crate::machine::no_such_machine;

#[expect(
    dead_code,
    reason = "the server half is the fake worker's, in the tests"
)]
pub mod proto {
    tonic::include_proto!("virtax.worker");
}

use proto::reach_client::ReachClient;
use proto::{
    CallRequest, CallStart, Chunk, ConsoleRequest, ConsoleStart, call_request, console_request,
};

pub type Pieces = Pin<Box<dyn Stream<Item = Result<Vec<u8>, Status>> + Send>>;

pub fn unreachable(machine: &str) -> Status {
    failure::failure(
        Code::Unavailable,
        "the machine's worker, or init in the machine, does not answer",
        "virtax.control.inside.Unreachable",
        &Unreachable {
            machine: machine.to_owned(),
        },
    )
}

fn lost(status: &Status) -> bool {
    failure::detail_name(status).is_none()
        && matches!(
            status.code(),
            Code::Unavailable | Code::Unknown | Code::Cancelled
        )
}

fn translated(status: Status, machine: &str) -> Status {
    match failure::detail_name(&status) {
        Some(name) => match name.strip_prefix("virtax.files.") {
            Some(failure) => failure::renamed(&status, &format!("virtax.control.fs.{failure}")),
            None => status,
        },
        None if matches!(
            status.code(),
            Code::Unavailable | Code::Unknown | Code::Cancelled
        ) =>
        {
            unreachable(machine)
        }
        None => status,
    }
}

impl Api {
    fn reach(
        &self,
        machine: &str,
        init: bool,
    ) -> Result<(ReachClient<InterceptedService<Channel, Carry>>, String), Status> {
        let state = self.state();
        let placed = state
            .machines
            .iter()
            .find(|placed| placed.id == machine)
            .ok_or_else(|| no_such_machine(machine))?;
        let kind = placed
            .shape
            .as_ref()
            .map_or(Kind::Oci, |shape| shape.kind());
        if init && kind == Kind::Efi {
            return Err(failure::failure(
                Code::FailedPrecondition,
                "nothing of virtax runs inside an efi machine",
                "virtax.machine.NoInit",
                &NoInit {
                    machine: machine.to_owned(),
                },
            ));
        }
        if placed.phase() != Phase::Running {
            return Err(failure::failure(
                Code::FailedPrecondition,
                "the machine cannot do this in the phase it is in",
                "virtax.machine.WrongPhase",
                &WrongPhase {
                    phase: placed.phase,
                    toward: None,
                },
            ));
        }
        let at = placed
            .on
            .as_ref()
            .and_then(|on| {
                state.members.iter().find_map(|member| {
                    match member.node.as_ref()?.kind.as_ref()? {
                        learner::Kind::Worker(worker) if &worker.name == on => {
                            Some(worker.at.clone())
                        }
                        _ => None,
                    }
                })
            })
            .ok_or_else(|| unreachable(machine))?;
        let channel = self
            .workers
            .to(&at, virtax_cluster::ports::WORKERS)
            .map_err(|_| unreachable(machine))?;
        let proof = NodeProof::new(self.cluster.common().node_key.as_ref());
        Ok((ReachClient::with_interceptor(channel, proof.carry()), at))
    }

    pub async fn call(&self, machine: &str, method: &str, said: Pieces) -> Result<Pieces, Status> {
        let (mut reach, at) = self.reach(machine, true)?;
        let start = CallRequest {
            request: Some(call_request::Request::Start(CallStart {
                machine: machine.to_owned(),
                method: method.to_owned(),
            })),
        };
        let (send, receive) = mpsc::channel(16);
        if send.send(start).await.is_err() {
            return Err(unreachable(machine));
        }
        let mut said = said;
        tokio::spawn(async move {
            while let Some(Ok(piece)) = said.next().await {
                let chunk = CallRequest {
                    request: Some(call_request::Request::Chunk(Chunk { bytes: piece })),
                };
                if send.send(chunk).await.is_err() {
                    break;
                }
            }
        });
        let mut req = tonic::Request::new(ReceiverStream::new(receive));
        if virtax_program::telemetry::grpc::classify_guest_method(method)
            == virtax_program::telemetry::grpc::GuestCallKind::Traced
        {
            use tracing_opentelemetry::OpenTelemetrySpanExt;
            let cx = tracing::Span::current().context();
            virtax_program::telemetry::propagate::inject_grpc(&cx, req.metadata_mut());
        }
        let answered = reach
            .call(req)
            .await
            .map_err(|status| {
                if lost(&status) {
                    self.workers.forget(&at);
                }
                translated(status, machine)
            })?
            .into_inner();
        let machine = machine.to_owned();
        Ok(Box::pin(answered.map(move |piece| {
            piece
                .map(|chunk| chunk.bytes)
                .map_err(|status| translated(status, &machine))
        })))
    }

    pub async fn unary<A: Message + Default>(
        &self,
        machine: &str,
        method: &str,
        asked: &impl Message,
    ) -> Result<A, Status> {
        let said: Pieces = Box::pin(tokio_stream::iter([Ok(asked.encode_to_vec())]));
        let mut answered = self.call(machine, method, said).await?;
        let mut answer = None;
        while let Some(piece) = answered.next().await {
            answer = Some(piece?);
        }
        let answer = answer.ok_or_else(|| unreachable(machine))?;
        A::decode(answer.as_slice()).map_err(|error| Status::internal(error.to_string()))
    }

    pub async fn serial(&self, machine: &str, typed: Pieces) -> Result<Pieces, Status> {
        let (mut reach, at) = self.reach(machine, false)?;
        let (send, receive) = mpsc::channel(16);
        let start = ConsoleRequest {
            request: Some(console_request::Request::Start(ConsoleStart {
                machine: machine.to_owned(),
            })),
        };
        if send.send(start).await.is_err() {
            return Err(unreachable(machine));
        }
        let mut typed = typed;
        tokio::spawn(async move {
            while let Some(Ok(piece)) = typed.next().await {
                let chunk = ConsoleRequest {
                    request: Some(console_request::Request::Chunk(Chunk { bytes: piece })),
                };
                if send.send(chunk).await.is_err() {
                    break;
                }
            }
        });
        let written = reach
            .console(ReceiverStream::new(receive))
            .await
            .map_err(|status| {
                if lost(&status) {
                    self.workers.forget(&at);
                }
                translated(status, machine)
            })?
            .into_inner();
        let machine = machine.to_owned();
        Ok(Box::pin(written.map(move |piece| {
            piece
                .map(|chunk| chunk.bytes)
                .map_err(|status| translated(status, &machine))
        })))
    }
}
