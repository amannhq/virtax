use std::time::Duration;

use anyhow::{Context, Result, bail};
use tonic::metadata::MetadataValue;
use tonic::transport::Endpoint;
use tonic::{Code, Request};
use virtax_cluster::proto::{Ingress, Learner, Worker, learner};
use virtax_control_api::cluster::cluster_client::ClusterClient;
use virtax_control_api::cluster::{JoinRequest, NodesAnswer, NodesRequest};

use crate::spec::ControlNode;
use crate::ssh::Tunnel;

pub struct ControlSession {
    leader_name: String,
    tunnel: Tunnel,
    api_key: String,
}

impl ControlSession {
    pub async fn connect_leader(controls: &[ControlNode], api_key: &str) -> Result<Self> {
        let first = controls
            .first()
            .context("cluster has no control nodes to connect to")?;
        let tunnel = Tunnel::open(&first.ssh, &first.at, virtax_control_api::PORT).await?;

        let leader_name = wait_for_leader(tunnel.local_port(), api_key).await?;
        if leader_name == first.name {
            return Ok(Self {
                leader_name,
                tunnel,
                api_key: api_key.to_owned(),
            });
        }

        tunnel.close().await;
        let leader = controls
            .iter()
            .find(|node| node.name == leader_name)
            .with_context(|| {
                format!("cluster reported leader '{leader_name}', which is not in cluster.toml")
            })?;
        let leader_tunnel = Tunnel::open(&leader.ssh, &leader.at, virtax_control_api::PORT).await?;
        Ok(Self {
            leader_name,
            tunnel: leader_tunnel,
            api_key: api_key.to_owned(),
        })
    }

    pub fn leader_name(&self) -> &str {
        &self.leader_name
    }

    pub async fn nodes(&self) -> Result<NodesAnswer> {
        nodes_on_port(self.tunnel.local_port(), &self.api_key).await
    }

    pub async fn join_worker(&self, name: &str, at: &str) -> Result<bool> {
        self.join(
            name,
            Learner {
                kind: Some(learner::Kind::Worker(Worker {
                    name: name.to_owned(),
                    at: at.to_owned(),
                })),
            },
        )
        .await
    }

    pub async fn join_ingress(&self, name: &str, at: &str) -> Result<bool> {
        self.join(
            name,
            Learner {
                kind: Some(learner::Kind::Ingress(Ingress {
                    name: name.to_owned(),
                    at: at.to_owned(),
                })),
            },
        )
        .await
    }

    async fn join(&self, name: &str, learner: Learner) -> Result<bool> {
        let current = self.nodes().await?;
        let already_joined = current.members.iter().any(|member| {
            member
                .node
                .as_ref()
                .and_then(|node| node.kind.as_ref())
                .is_some_and(|kind| match kind {
                    learner::Kind::Worker(worker) => worker.name == name,
                    learner::Kind::Ingress(ingress) => ingress.name == name,
                })
        });
        if already_joined {
            return Ok(false);
        }

        let mut client = client_on_port(self.tunnel.local_port()).await?;
        let request = authorized_request(
            JoinRequest {
                node: Some(learner),
            },
            &self.api_key,
        )?;
        match client.join(request).await {
            Ok(_) => Ok(true),
            Err(status) if status.code() == Code::AlreadyExists => Ok(false),
            Err(status) => bail!("Cluster/Join failed for '{name}': {status}"),
        }
    }

    pub async fn close(self) {
        self.tunnel.close().await;
    }
}

async fn wait_for_leader(local_port: u16, api_key: &str) -> Result<String> {
    for _ in 0..60 {
        if let Ok(answer) = nodes_on_port(local_port, api_key).await
            && let Some(leader) = answer.leader
            && !leader.is_empty()
        {
            return Ok(leader);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    bail!("timed out waiting for control plane leader election")
}

async fn nodes_on_port(local_port: u16, api_key: &str) -> Result<NodesAnswer> {
    let mut client = client_on_port(local_port).await?;
    let request = authorized_request(NodesRequest {}, api_key)?;
    let response = client
        .nodes(request)
        .await
        .context("Cluster/Nodes RPC failed")?;
    Ok(response.into_inner())
}

async fn client_on_port(local_port: u16) -> Result<ClusterClient<tonic::transport::Channel>> {
    let uri = format!("http://127.0.0.1:{local_port}");
    let channel = Endpoint::from_shared(uri)?
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .connect()
        .await
        .with_context(|| {
            format!("failed to connect to tunneled control API on 127.0.0.1:{local_port}")
        })?;
    Ok(ClusterClient::new(channel))
}

fn authorized_request<T>(message: T, api_key: &str) -> Result<Request<T>> {
    let mut request = Request::new(message);
    let value: MetadataValue<_> = format!("Bearer {api_key}")
        .parse()
        .context("invalid authorization header value for API key")?;
    request.metadata_mut().insert("authorization", value);
    Ok(request)
}
