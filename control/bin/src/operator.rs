use std::path::Path;

use anyhow::{Context, bail};
use virtax_cluster::apply::Outcome;
use virtax_cluster::proof::NodeProof;
use virtax_cluster::proto::nodes_client::NodesClient;
use virtax_cluster::proto::{
    ApiKey, Change, CreateKey, KeysRequest, ProposeRequest, Reported, RevokeKey, VolumeLook,
    VolumesRequest, change, reported, volumes_request,
};
use virtax_cluster::{Configuration, ports};
use virtax_machine::proto::Described;

use crate::api::{Kind, new_id, now, random_hex};
use crate::gate::{self, OPERATOR};

type Nodes = NodesClient<
    tonic::service::interceptor::InterceptedService<
        tonic::transport::Channel,
        virtax_cluster::proof::Carry,
    >,
>;

fn nodes(config: &Path) -> anyhow::Result<Nodes> {
    let Configuration { common, own } = Configuration::load(config)?;
    let proof = NodeProof::new(common.node_key.as_ref());
    let channel = virtax_program::tcp_channel(own.at.as_str(), ports::NODES)?;
    Ok(NodesClient::with_interceptor(channel, proof.carry()))
}

async fn propose(config: &Path, change: change::Change) -> anyhow::Result<Outcome> {
    let Configuration { common, own } = Configuration::load(config)?;
    let proof = NodeProof::new(common.node_key.as_ref());
    let mut ats = vec![own.at.to_string()];
    ats.extend(
        common
            .controls
            .iter()
            .map(|control| control.at.to_string())
            .filter(|at| *at != own.at.to_string()),
    );
    let mut last = None;
    for at in ats {
        let channel = virtax_program::tcp_channel(&at, ports::NODES)?;
        let answer = NodesClient::with_interceptor(channel, proof.carry())
            .propose(ProposeRequest {
                from: own.name.to_string(),
                change: Some(Change {
                    change: Some(change.clone()),
                }),
                trace: None,
            })
            .await;
        match answer {
            Ok(answer) => {
                return serde_json::from_slice(&answer.into_inner().outcome)
                    .context("the control node's answer cannot be read");
            }
            Err(status) if virtax_cluster::never_proposed(&status) => last = Some(status),
            Err(status) => {
                return Err(status)
                    .context("the control node may or may not have taken the change; look before trying again");
            }
        }
    }
    match last {
        Some(status) => Err(status).context("no control node took the change"),
        None => bail!("the configuration names no control node"),
    }
}

pub async fn keys(config: &Path) -> anyhow::Result<()> {
    let mut nodes = nodes(config)?;
    let keys = nodes
        .keys(KeysRequest {
            of: OPERATOR.to_owned(),
        })
        .await
        .context("the control node did not list the keys")?
        .into_inner()
        .keys;
    println!("ID\tNAME\tMADE\tUSED");
    let time = |at: Option<&prost_types::Timestamp>| {
        at.map_or_else(
            || String::from("-"),
            |at| {
                prost_types::Timestamp {
                    seconds: at.seconds,
                    nanos: 0,
                }
                .to_string()
            },
        )
    };
    for key in keys {
        println!(
            "{}\t{}\t{}\t{}",
            key.id,
            if key.name.is_empty() { "-" } else { &key.name },
            time(key.made.as_ref()),
            time(key.used.as_ref())
        );
    }
    Ok(())
}

pub async fn empty(config: &Path, layer: String) -> anyhow::Result<()> {
    let volumes = nodes(config)?
        .volumes(VolumesRequest {
            of: Some(volumes_request::Of::Layer(layer.clone())),
        })
        .await
        .context("the control node did not say which disks have the layer")?
        .into_inner()
        .volumes;
    emptiable(&layer, &volumes)?;
    let outcome = propose(
        config,
        change::Change::Reported(Reported {
            reported: Some(reported::Reported::Empty(layer.clone())),
            ..Default::default()
        }),
    )
    .await?;
    match outcome {
        Outcome::Done(_) => {
            eprintln!("the layer {layer} is recorded empty and whole");
            Ok(())
        }
        Outcome::Refused(refusal) => bail!("the cluster refused: {}", refusal.reason),
    }
}

/// Whether `layer` may be recorded empty and whole, as the disks whose chain
/// has it stand: frozen in each, with nothing of it in the pool, and in no
/// disk a worker has open or still holds, since such a worker may have
/// writes for it that are not in the pool yet.
fn emptiable(layer: &str, volumes: &[VolumeLook]) -> anyhow::Result<()> {
    if volumes.is_empty() {
        bail!("no disk has the layer {layer} in its chain: nothing is recorded");
    }
    for volume in volumes {
        let disk = &volume.name;
        if let Some(worker) = &volume.open {
            bail!(
                "the layer {layer} is in disk {disk}, which worker {worker} has open and may still write: nothing is recorded"
            );
        }
        if let Some(worker) = &volume.held {
            bail!(
                "the layer {layer} is in disk {disk}, which worker {worker} still holds and may have writes for that are not in the pool yet: nothing is recorded; ask again once that worker has let the disk go"
            );
        }
        for known in volume.chain.iter().filter(|known| known.layer == layer) {
            if known.live {
                bail!(
                    "the layer {layer} is disk {disk}'s live layer, not a frozen one: nothing is recorded"
                );
            }
            if known.segments > 0 {
                bail!(
                    "the layer {layer} has {} segments in the pool: it was written, and is not empty: nothing is recorded",
                    known.segments
                );
            }
        }
    }
    Ok(())
}

pub async fn compact(config: &Path) -> anyhow::Result<()> {
    let mut nodes = nodes(config)?;
    let answer = nodes
        .compact(virtax_cluster::proto::CompactRequest {})
        .await
        .context("the control node did not compact its log")?
        .into_inner();
    println!(
        "the state is kept as a snapshot at {} and the log is purged up to {}",
        answer.snapshot, answer.purged
    );
    Ok(())
}

pub async fn revoke(config: &Path, key: String) -> anyhow::Result<()> {
    let outcome = propose(
        config,
        change::Change::RevokeKey(RevokeKey {
            key: key.clone(),
            of: OPERATOR.to_owned(),
        }),
    )
    .await?;
    match outcome {
        Outcome::Done(_) => {
            eprintln!("revoked the API key {key} of {OPERATOR}");
            Ok(())
        }
        Outcome::Refused(refusal) => bail!("the cluster refused: {}", refusal.reason),
    }
}

pub async fn key(config: &Path, name: Option<String>) -> anyhow::Result<()> {
    let secret = format!("vxk_{}", random_hex(32));
    let outcome = propose(
        config,
        change::Change::CreateKey(CreateKey {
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
        }),
    )
    .await?;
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

#[cfg(test)]
mod emptiable_tests {
    use virtax_cluster::proto::LayerLook;

    use super::*;

    fn volume(open: Option<&str>, held: Option<&str>, live: bool, segments: u32) -> VolumeLook {
        VolumeLook {
            name: String::from("dsk_1"),
            open: open.map(String::from),
            held: held.map(String::from),
            chain: vec![LayerLook {
                layer: String::from("lyr_1"),
                live,
                whole: false,
                segments,
            }],
        }
    }

    fn refusal(volumes: &[VolumeLook]) -> String {
        emptiable("lyr_1", volumes)
            .expect_err("refused")
            .to_string()
    }

    #[test]
    fn a_layer_is_recorded_empty_only_where_no_worker_has_or_holds_its_disk_and_nothing_of_it_is_in_the_pool()
     {
        emptiable("lyr_1", &[volume(None, None, false, 0)]).expect("a frozen layer nobody holds");
        assert!(refusal(&[]).contains("no disk has the layer"));
        assert!(
            refusal(&[volume(Some("worker-0"), Some("worker-0"), false, 0)]).contains("has open")
        );
        let held = refusal(&[volume(None, Some("worker-0"), false, 0)]);
        assert!(
            held.contains("still holds") && held.contains("worker-0"),
            "{held}"
        );
        assert!(refusal(&[volume(None, None, true, 0)]).contains("live layer"));
        assert!(refusal(&[volume(None, None, false, 2)]).contains("2 segments"));
    }
}
