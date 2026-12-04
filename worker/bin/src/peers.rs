use tokio::sync::{mpsc, oneshot};
use tonic::{Request, Response, Status};

use crate::names::{MachineId, NodeName};
use crate::proto::{self as wire, workers_server::Workers};

pub type Client = wire::workers_client::WorkersClient<
    tonic::service::interceptor::InterceptedService<
        virtax_program::telemetry::grpc::GrpcClientService<tonic::transport::Channel>,
        virtax_cluster::proof::Carry,
    >,
>;

#[derive(Debug)]
pub enum Asked {
    Expect {
        machine: MachineId,
        from: NodeName,
        /// How the machine is built where it runs now, as its vmm there
        /// says: what the vmm kept for it here is built ahead as.
        built: Option<virtax_vmm::AsBuilt>,
        /// Which attempt of the move this is; empty when the other worker
        /// does not say.
        attempt: String,
    },
    Bring(wire::Coming),
    Forget {
        machine: MachineId,
        from: NodeName,
        /// The attempt called off; none for whatever attempt is expected.
        attempt: Option<String>,
    },
    /// A round's pages from one sender: written by a task of their own, so
    /// that several senders write at once, and answered with what they held.
    Pages(Box<Pages>),
    /// The last of a moving machine, sent while it is held still: its state
    /// and its last pages, answered once it is ready to run here.
    Last(Box<Last>),
    /// The move is agreed: the machine runs here at once; answered once it
    /// does.
    Run {
        machine: MachineId,
        /// The worker it moved from sends it again when told it was lost
        /// here: only then is it told so.
        sends_again: bool,
        ran: oneshot::Sender<Result<Ran, NotRun>>,
    },
    /// How far a disk of a machine moving here is in the pool: answered once
    /// this worker has followed it there.
    /// A moving machine is held still where it runs: its packets come here
    /// from now on. Answered by a task of its own, never behind the machine's
    /// other jobs.
    Redirect {
        request: wire::RedirectRequest,
        redirected: oneshot::Sender<Result<u64, String>>,
    },
    /// The connections of a machine moving here, carried with nothing
    /// pointed. Answered by a task of its own.
    Carry {
        request: wire::CarryRequest,
        carried: oneshot::Sender<Result<u64, String>>,
    },
    Pushed {
        request: wire::PushedRequest,
        followed: oneshot::Sender<Result<wire::PushedAnswer, String>>,
    },
}

#[derive(Debug)]
pub struct Last {
    pub first: wire::LastChunk,
    pub rest: tonic::Streaming<wire::LastChunk>,
    pub ready: oneshot::Sender<Result<u64, String>>,
}

/// Why a machine does not run here as asked: refused for now, or what was
/// sent of it is no longer here, so that the worker it moved from must send
/// it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotRun {
    Refused(String),
    Lost(String),
}

/// What one call of a round's pages came to here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    pub bytes: u64,
    /// Whether a vmm is built ahead here for the machine.
    pub prepared: bool,
    /// How long the call waited for chunks, and laid them, in microseconds.
    pub waited_us: u64,
    pub laid_us: u64,
}

#[derive(Debug)]
pub struct Pages {
    pub first: wire::PageChunk,
    pub rest: tonic::Streaming<wire::PageChunk>,
    pub held: oneshot::Sender<Result<Held, NotHeld>>,
}

/// Why a call of a round's pages was not held here: refused, which the
/// worker it comes from takes as it is, or stalled at one of this worker's
/// own bounds, which a fresh connection may cure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotHeld {
    Refused(String),
    Stalled(String),
}

/// A moved machine runs here: microseconds from the call to it running, and
/// how long it had been running when that was answered, when known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ran {
    pub ran_us: u64,
    pub ran_ago_us: Option<u64>,
}

#[derive(Debug)]
pub struct Asking {
    pub asked: Asked,
    pub answer: oneshot::Sender<Result<(), String>>,
    pub since: std::time::Instant,
}

pub struct Peers {
    asking: mpsc::Sender<Asking>,
}

pub fn peers() -> (Peers, mpsc::Receiver<Asking>) {
    let (asking, asked) = mpsc::channel(16);
    (Peers { asking }, asked)
}

impl Peers {
    async fn ask(&self, asked: Asked) -> Result<(), Status> {
        let (answer, answered) = oneshot::channel();
        self.asking
            .send(Asking {
                asked,
                answer,
                since: std::time::Instant::now(),
            })
            .await
            .map_err(|_| Status::unavailable("this worker does not take machines now"))?;
        answered
            .await
            .map_err(|_| Status::unavailable("this worker stopped before it answered"))?
            .map_err(Status::failed_precondition)
    }
}

#[tonic::async_trait]
impl Workers for Peers {
    async fn expect(
        &self,
        request: Request<wire::ExpectRequest>,
    ) -> Result<Response<wire::ExpectAnswer>, Status> {
        let wire::ExpectRequest {
            machine,
            from,
            built,
            attempt,
        } = request.into_inner();
        self.ask(Asked::Expect {
            machine: machine.as_str().into(),
            from: from.as_str().into(),
            built,
            attempt,
        })
        .await?;
        Ok(Response::new(wire::ExpectAnswer {
            expecting: machine,
            runs: true,
            parts: true,
        }))
    }

    async fn bring(
        &self,
        request: Request<wire::Coming>,
    ) -> Result<Response<wire::BringAnswer>, Status> {
        let coming = request.into_inner();
        let machine = coming.machine.clone();
        self.ask(Asked::Bring(coming)).await?;
        Ok(Response::new(wire::BringAnswer { brought: machine }))
    }

    async fn forget(
        &self,
        request: Request<wire::ForgetRequest>,
    ) -> Result<Response<wire::ForgetAnswer>, Status> {
        let wire::ForgetRequest {
            machine,
            from,
            attempt,
        } = request.into_inner();
        self.ask(Asked::Forget {
            machine: machine.as_str().into(),
            from: from.as_str().into(),
            attempt: (!attempt.is_empty()).then_some(attempt),
        })
        .await?;
        Ok(Response::new(wire::ForgetAnswer { forgotten: machine }))
    }

    async fn pages(
        &self,
        request: Request<tonic::Streaming<wire::PageChunk>>,
    ) -> Result<Response<wire::PagesHeld>, Status> {
        let mut rest = request.into_inner();
        let first = rest.message().await?.ok_or_else(|| {
            Status::invalid_argument("a call of pages carries at least one chunk")
        })?;
        let (machine, round) = (first.machine.clone(), first.round);
        let (held, written) = oneshot::channel();
        self.ask(Asked::Pages(Box::new(Pages { first, rest, held })))
            .await?;
        let held = written
            .await
            .map_err(|_| Status::unavailable("this worker stopped before it held the pages"))?
            .map_err(|not| match not {
                NotHeld::Refused(why) => Status::failed_precondition(why),
                NotHeld::Stalled(why) => Status::unavailable(why),
            })?;
        Ok(Response::new(wire::PagesHeld {
            machine,
            round,
            bytes: held.bytes,
            prepared: held.prepared,
            waited_us: held.waited_us,
            laid_us: held.laid_us,
        }))
    }

    async fn last(
        &self,
        request: Request<tonic::Streaming<wire::LastChunk>>,
    ) -> Result<Response<wire::LastReady>, Status> {
        let mut rest = request.into_inner();
        let first = rest
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("a call of last carries at least one chunk"))?;
        let machine = first.machine.clone();
        let (ready, readied) = oneshot::channel();
        self.ask(Asked::Last(Box::new(Last { first, rest, ready })))
            .await?;
        let ready_us = readied
            .await
            .map_err(|_| Status::unavailable("this worker stopped before the machine was ready"))?
            .map_err(Status::failed_precondition)?;
        Ok(Response::new(wire::LastReady { machine, ready_us }))
    }

    async fn run(
        &self,
        request: Request<wire::RunRequest>,
    ) -> Result<Response<wire::RunAnswer>, Status> {
        let wire::RunRequest {
            machine,
            sends_again,
            ..
        } = request.into_inner();
        let (ran, done) = oneshot::channel();
        self.ask(Asked::Run {
            machine: machine.as_str().into(),
            sends_again,
            ran,
        })
        .await?;
        let Ran { ran_us, ran_ago_us } = done
            .await
            .map_err(|_| Status::unavailable("this worker stopped before the machine ran"))?
            .map_err(|not| match not {
                NotRun::Refused(why) => Status::failed_precondition(why),
                NotRun::Lost(why) => Status::not_found(why),
            })?;
        Ok(Response::new(wire::RunAnswer {
            machine,
            ran_us,
            ran_ago_us,
        }))
    }

    async fn redirect(
        &self,
        request: Request<wire::RedirectRequest>,
    ) -> Result<Response<wire::RedirectAnswer>, Status> {
        let request = request.into_inner();
        let machine = request.machine.clone();
        let (redirected, answered) = oneshot::channel();
        self.ask(Asked::Redirect {
            request,
            redirected,
        })
        .await?;
        let redirected_us = answered
            .await
            .map_err(|_| {
                Status::unavailable("this worker stopped before it took the machine's packets")
            })?
            .map_err(Status::failed_precondition)?;
        Ok(Response::new(wire::RedirectAnswer {
            machine,
            redirected_us,
        }))
    }

    async fn carry(
        &self,
        request: Request<wire::CarryRequest>,
    ) -> Result<Response<wire::CarryAnswer>, Status> {
        let request = request.into_inner();
        let machine = request.machine.clone();
        let (carried, answered) = oneshot::channel();
        self.ask(Asked::Carry { request, carried }).await?;
        let carried_us = answered
            .await
            .map_err(|_| {
                Status::unavailable("this worker stopped before it carried the connections")
            })?
            .map_err(Status::failed_precondition)?;
        Ok(Response::new(wire::CarryAnswer {
            machine,
            carried_us,
        }))
    }

    async fn pushed(
        &self,
        request: Request<wire::PushedRequest>,
    ) -> Result<Response<wire::PushedAnswer>, Status> {
        let (followed, answered) = oneshot::channel();
        self.ask(Asked::Pushed {
            request: request.into_inner(),
            followed,
        })
        .await?;
        let answer = answered
            .await
            .map_err(|_| Status::unavailable("this worker stopped before it followed the disk"))?
            .map_err(Status::failed_precondition)?;
        Ok(Response::new(answer))
    }
}

fn address(text: &str) -> Option<std::net::Ipv4Addr> {
    text.parse().ok()
}

fn flow_to_wire(flow: &virtax_network::Flow) -> wire::Flow {
    wire::Flow {
        machine: flow.machine.to_string(),
        machine_port: u32::from(flow.machine_port),
        other: flow.other.to_string(),
        other_port: u32::from(flow.other_port),
        transport: match flow.transport {
            virtax_network::Transport::Tcp => wire::Transport::Tcp,
            virtax_network::Transport::Udp => wire::Transport::Udp,
        }
        .into(),
    }
}

fn flow_of(flow: Option<&wire::Flow>) -> Option<virtax_network::Flow> {
    let flow = flow?;
    Some(virtax_network::Flow {
        machine: address(&flow.machine)?,
        machine_port: u16::try_from(flow.machine_port).ok()?,
        other: address(&flow.other)?,
        other_port: u16::try_from(flow.other_port).ok()?,
        transport: match wire::Transport::try_from(flow.transport).ok()? {
            wire::Transport::Tcp => virtax_network::Transport::Tcp,
            wire::Transport::Udp => virtax_network::Transport::Udp,
        },
    })
}

pub fn connections_to_wire(connections: &virtax_network::Connections) -> wire::Connections {
    wire::Connections {
        public: connections
            .public
            .iter()
            .map(|public| wire::PublicFlow {
                flow: Some(flow_to_wire(&public.flow)),
                ingress: public.ingress.to_string(),
                answers: public.answers.map(|under| under.to_string()),
            })
            .collect(),
        outside: connections
            .outside
            .iter()
            .map(|outside| wire::OutsideFlow {
                flow: Some(flow_to_wire(&outside.flow)),
                card_of: outside.card_of.to_string(),
                idle_ms: u64::try_from(outside.idle.as_millis()).unwrap_or(u64::MAX),
                left_ms: outside
                    .left
                    .map(|left| u64::try_from(left.as_millis()).unwrap_or(u64::MAX)),
            })
            .collect(),
    }
}

pub fn connections_of(connections: &wire::Connections) -> virtax_network::Connections {
    virtax_network::Connections {
        public: connections
            .public
            .iter()
            .filter_map(|public| {
                Some(virtax_network::PublicFlow {
                    flow: flow_of(public.flow.as_ref())?,
                    ingress: address(&public.ingress)?,
                    answers: public
                        .answers
                        .as_deref()
                        .and_then(|under| under.parse().ok()),
                })
            })
            .collect(),
        outside: connections
            .outside
            .iter()
            .filter_map(|outside| {
                Some(virtax_network::OutsideFlow {
                    flow: flow_of(outside.flow.as_ref())?,
                    card_of: address(&outside.card_of)?,
                    idle: std::time::Duration::from_millis(outside.idle_ms),
                    left: outside.left_ms.map(std::time::Duration::from_millis),
                })
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_cross_between_workers_unchanged() {
        let flow = virtax_network::Flow {
            machine: "10.64.0.3".parse().unwrap(),
            machine_port: 5432,
            other: "203.0.113.9".parse().unwrap(),
            other_port: 40_000,
            transport: virtax_network::Transport::Tcp,
        };
        let connections = virtax_network::Connections {
            public: vec![
                virtax_network::PublicFlow {
                    flow,
                    ingress: "10.20.63.11".parse().unwrap(),
                    answers: None,
                },
                virtax_network::PublicFlow {
                    flow: virtax_network::Flow {
                        other_port: 40_001,
                        ..flow
                    },
                    ingress: "10.20.63.11".parse().unwrap(),
                    answers: Some("203.0.113.10:443".parse().unwrap()),
                },
            ],
            outside: vec![virtax_network::OutsideFlow {
                flow: virtax_network::Flow {
                    transport: virtax_network::Transport::Udp,
                    ..flow
                },
                card_of: "10.20.63.21".parse().unwrap(),
                idle: std::time::Duration::from_millis(1500),
                left: Some(std::time::Duration::from_secs(60)),
            }],
        };
        assert_eq!(
            connections_of(&connections_to_wire(&connections)),
            connections
        );
    }
}
