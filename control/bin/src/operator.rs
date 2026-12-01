use std::path::Path;

use anyhow::{Context, bail};
use virtax_cluster::apply::Outcome;
use virtax_cluster::proof::NodeProof;
use virtax_cluster::proto::nodes_client::NodesClient;
use virtax_cluster::proto::{ApiKey, Change, CreateKey, ProposeRequest, change};
use virtax_cluster::{Configuration, ports};
use virtax_machine::proto::Described;

use crate::api::{Kind, new_id, now, random_hex};
use crate::gate::{self, OPERATOR};

pub async fn key(config: &Path, name: Option<String>) -> anyhow::Result<()> {
    let Configuration { common, own } = Configuration::load(config)?;
    let proof = NodeProof::new(common.node_key.as_ref());
    let channel = virtax_program::tcp_channel(own.at.as_str(), ports::NODES)?;
    let mut nodes = NodesClient::with_interceptor(channel, proof.carry());
    let secret = format!("vxk_{}", random_hex(32));
    let change = Change {
        change: Some(change::Change::CreateKey(CreateKey {
            id: new_id(Kind::Key),
            of: OPERATOR.to_owned(),
            made: Some(now()),
            expires: None,
            described: name.map(|name| Described {
                name: Some(name),
                labels: None,
                tags: None,
            }),
            hash: gate::hash(&secret),
        })),
    };
    let answer = nodes
        .propose(ProposeRequest {
            from: own.name.to_string(),
            change: Some(change),
        })
        .await
        .context("the control node did not take the key")?
        .into_inner();
    let outcome: Outcome = serde_json::from_slice(&answer.outcome)
        .context("the control node's answer cannot be read")?;
    match outcome {
        Outcome::Done(answer) => {
            let key: ApiKey = answer.decode()?;
            eprintln!("made the API key {} of {OPERATOR}", key.id);
            println!("{secret}");
            Ok(())
        }
        Outcome::Refused(refusal) => bail!("the cluster refused the key: {}", refusal.reason),
    }
}
