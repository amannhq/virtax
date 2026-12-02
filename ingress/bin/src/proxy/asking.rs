use tokio::sync::watch;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::Channel;
use virtax_cluster::apply::Outcome;
use virtax_cluster::proof::{Carry, NodeProof};
use virtax_cluster::proto::nodes_client::NodesClient;
use virtax_cluster::proto::{self, NotHibernated, ProposeRequest, WakeForHost, change};
use virtax_cluster::{Control, NodeName, ports, raft};
use virtax_machine::MachineId;

use super::wake::{Asked, Asker};
use crate::state::HostId;

const NOT_HIBERNATED: &str = "virtax.cluster.NotHibernated";

/// Asks the cluster to wake a host's machine with a change this node
/// proposes, as it proposes its other reports, with its own proof.
pub struct Asking {
    from: NodeName,
    controls: Vec<(Control, NodesClient<InterceptedService<Channel, Carry>>)>,
    leading: watch::Receiver<Option<u64>>,
}

impl Asking {
    pub fn new(
        from: NodeName,
        controls: &[Control],
        proof: NodeProof,
        leading: watch::Receiver<Option<u64>>,
    ) -> Self {
        let controls = controls
            .iter()
            .filter_map(|control| {
                match virtax_program::tcp_channel(control.at.as_str(), ports::NODES) {
                    Ok(channel) => Some((
                        control.clone(),
                        NodesClient::with_interceptor(channel, proof.carry()),
                    )),
                    Err(error) => {
                        tracing::warn!(control = %control.name, %error, "cannot reach a control node");
                        None
                    }
                }
            })
            .collect();
        Self {
            from,
            controls,
            leading,
        }
    }
}

impl Asker for Asking {
    fn wake(&self, machine: &MachineId, host: &HostId) -> Asked {
        let leader = *self.leading.borrow();
        let mut clients: Vec<_> = self.controls.clone();
        clients.sort_by_key(|(control, _)| Some(raft::id(&control.name)) != leader);
        let request = ProposeRequest {
            from: self.from.to_string(),
            change: Some(proto::Change {
                change: Some(change::Change::WakeForHost(WakeForHost {
                    host: host.to_string(),
                    machine: machine.to_string(),
                })),
            }),
            trace: None,
        };
        Box::pin(async move {
            let mut last = String::from("no control node is known");
            for (control, mut client) in clients {
                match client.propose(request.clone()).await {
                    Ok(answer) => {
                        let outcome: Option<Outcome> =
                            serde_json::from_slice(&answer.into_inner().outcome).ok();
                        return match outcome {
                            Some(Outcome::Refused(refusal))
                                if refusal.detail_type == NOT_HIBERNATED =>
                            {
                                let machine = refusal
                                    .decode::<NotHibernated>()
                                    .map(|found| found.machine)
                                    .unwrap_or_default();
                                tracing::debug!(%machine, "the machine is waking already");
                                Ok(())
                            }
                            Some(Outcome::Refused(refusal)) => Err(refusal.reason),
                            Some(Outcome::Done(_)) | None => Ok(()),
                        };
                    }
                    Err(status) => {
                        tracing::debug!(control = %control.name, %status, "a control node did not take the wake");
                        last = status.message().to_owned();
                    }
                }
            }
            Err(last)
        })
    }
}
