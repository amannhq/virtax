use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde::Serialize;
use virtax_cluster::Configuration;

use crate::spec::{
    ClusterSpec, ControlNode, IngressNode, NamespacePoolSpec, NvmeTargetSpec, TelemetrySpec,
    WorkerNode,
};
use crate::state::ClusterState;

pub struct RenderedCluster {
    pub controls: Vec<RenderedControl>,
    pub workers: Vec<RenderedWorker>,
    pub ingress: Vec<RenderedIngress>,
}

pub struct RenderedControl {
    pub control_toml: String,
    pub console_env: String,
}

pub struct RenderedWorker {
    pub worker_toml: String,
    pub storage_toml: String,
    pub worker_env: String,
}

pub struct RenderedIngress {
    pub ingress_toml: String,
    pub ingress_env: String,
}

pub fn render_all(spec: &ClusterSpec, state: &ClusterState) -> Result<RenderedCluster> {
    let common = build_common_table(spec, state)?;

    let mut controls = Vec::with_capacity(spec.control.len());
    for node in &spec.control {
        let control_toml = render_node_toml(&common, own_for_control(node)?)?;
        validate_virtax_config(&node.name, &control_toml)?;
        let console_listen = node.console_listen_addr()?;
        let console_env = format!(
            "VIRTAX_CONSOLE_LISTEN={console_listen}\nVIRTAX_CONSOLE_CONTROL={}\n",
            node.at
        );
        controls.push(RenderedControl {
            control_toml,
            console_env,
        });
    }

    let mut workers = Vec::with_capacity(spec.worker.len());
    for node in &spec.worker {
        let worker_toml = render_node_toml(&common, own_for_worker(node))?;
        validate_virtax_config(&node.name, &worker_toml)?;
        let storage_toml = render_storage_toml(node, spec.cluster.telemetry.as_ref())?;
        let worker_env = render_worker_env(node)?;
        workers.push(RenderedWorker {
            worker_toml,
            storage_toml,
            worker_env,
        });
    }

    let mut ingress = Vec::with_capacity(spec.ingress.len());
    for node in &spec.ingress {
        let ingress_toml = render_node_toml(&common, own_for_ingress(node)?)?;
        validate_virtax_config(&node.name, &ingress_toml)?;
        let ingress_env = render_ingress_env(node);
        ingress.push(RenderedIngress {
            ingress_toml,
            ingress_env,
        });
    }

    Ok(RenderedCluster {
        controls,
        workers,
        ingress,
    })
}

fn build_common_table(
    spec: &ClusterSpec,
    state: &ClusterState,
) -> Result<toml::map::Map<String, toml::Value>> {
    let mut common = toml::map::Map::new();

    let controls: Vec<toml::Value> = spec
        .control
        .iter()
        .map(|node| {
            let mut table = toml::map::Map::new();
            table.insert("name".to_owned(), toml::Value::String(node.name.clone()));
            table.insert("at".to_owned(), toml::Value::String(node.at.clone()));
            toml::Value::Table(table)
        })
        .collect();
    common.insert("controls".to_owned(), toml::Value::Array(controls));
    common.insert("kek".to_owned(), toml::Value::String(state.kek.clone()));
    common.insert(
        "node_key".to_owned(),
        toml::Value::String(state.node_key.clone()),
    );

    if let Some(addresses) = &spec.cluster.addresses {
        common.insert(
            "addresses".to_owned(),
            toml::Value::String(addresses.clone()),
        );
    }
    if !spec.cluster.name_servers.is_empty() {
        common.insert(
            "name_servers".to_owned(),
            toml::Value::Array(
                spec.cluster
                    .name_servers
                    .iter()
                    .cloned()
                    .map(toml::Value::String)
                    .collect(),
            ),
        );
    }
    if !spec.cluster.ranges.is_empty() {
        common.insert(
            "ranges".to_owned(),
            toml::Value::Array(spec.cluster.ranges.clone()),
        );
    }
    if let Some(api) = &spec.cluster.api {
        common.insert("api".to_owned(), api.clone());
    }
    if let Some(console) = &spec.cluster.console {
        common.insert("console".to_owned(), console.clone());
    }
    if let Some(sign_in) = &spec.cluster.sign_in {
        common.insert("sign_in".to_owned(), sign_in.clone());
    }
    if !spec.cluster.host_services.is_empty() {
        common.insert(
            "host_services".to_owned(),
            toml::Value::Array(spec.cluster.host_services.clone()),
        );
    }
    if !spec.cluster.guest_services.is_empty() {
        common.insert(
            "guest_services".to_owned(),
            toml::Value::Array(spec.cluster.guest_services.clone()),
        );
    }
    if let Some(telemetry) = &spec.cluster.telemetry {
        common.insert("telemetry".to_owned(), toml::Value::try_from(telemetry)?);
    }

    if spec.cluster.issuers.is_empty() {
        let Some(cert) = &state.ca_cert_pem else {
            bail!("default CA certificate was not initialized");
        };
        let Some(key) = &state.ca_key_pem else {
            bail!("default CA key was not initialized");
        };
        let mut ca = toml::map::Map::new();
        ca.insert("kind".to_owned(), toml::Value::String("ca".to_owned()));
        ca.insert("name".to_owned(), toml::Value::String("default".to_owned()));
        ca.insert("certificate".to_owned(), toml::Value::String(cert.clone()));
        ca.insert("key".to_owned(), toml::Value::String(key.clone()));
        common.insert(
            "issuers".to_owned(),
            toml::Value::Array(vec![toml::Value::Table(ca)]),
        );
        let default_issuer = spec
            .cluster
            .default_issuer
            .clone()
            .unwrap_or_else(|| "default".to_owned());
        common.insert(
            "default_issuer".to_owned(),
            toml::Value::String(default_issuer),
        );
    } else {
        common.insert(
            "issuers".to_owned(),
            toml::Value::Array(spec.cluster.issuers.clone()),
        );
        if let Some(default_issuer) = &spec.cluster.default_issuer {
            common.insert(
                "default_issuer".to_owned(),
                toml::Value::String(default_issuer.clone()),
            );
        }
    }

    Ok(common)
}

fn own_for_control(node: &ControlNode) -> Result<toml::map::Map<String, toml::Value>> {
    let mut own = toml::map::Map::new();
    own.insert("name".to_owned(), toml::Value::String(node.name.clone()));
    own.insert("at".to_owned(), toml::Value::String(node.at.clone()));
    own.insert(
        "listen".to_owned(),
        toml::Value::String(node.listen_ip()?.to_string()),
    );
    own.insert(
        "keep".to_owned(),
        toml::Value::String("/var/lib/virtax".to_owned()),
    );
    Ok(own)
}

fn own_for_worker(node: &WorkerNode) -> toml::map::Map<String, toml::Value> {
    let mut own = toml::map::Map::new();
    own.insert("name".to_owned(), toml::Value::String(node.name.clone()));
    own.insert("at".to_owned(), toml::Value::String(node.at.to_string()));
    own.insert(
        "listen".to_owned(),
        toml::Value::String(node.listen_ip().to_string()),
    );
    if let Some(spare) = node.spare {
        own.insert("spare".to_owned(), toml::Value::Integer(i64::from(spare)));
    }
    own.insert(
        "keep".to_owned(),
        toml::Value::String("/var/lib/virtax".to_owned()),
    );
    own
}

fn own_for_ingress(node: &IngressNode) -> Result<toml::map::Map<String, toml::Value>> {
    let mut own = toml::map::Map::new();
    own.insert("name".to_owned(), toml::Value::String(node.name.clone()));
    own.insert("at".to_owned(), toml::Value::String(node.at.clone()));
    own.insert(
        "listen".to_owned(),
        toml::Value::String(node.listen_ip()?.to_string()),
    );
    own.insert(
        "addresses".to_owned(),
        toml::Value::Array(
            node.addresses
                .iter()
                .cloned()
                .map(toml::Value::String)
                .collect(),
        ),
    );
    if let Some(dns) = &node.dns {
        own.insert("dns".to_owned(), toml::Value::try_from(dns)?);
    }
    own.insert(
        "keep".to_owned(),
        toml::Value::String("/var/lib/virtax".to_owned()),
    );
    Ok(own)
}

fn render_node_toml(
    common: &toml::map::Map<String, toml::Value>,
    own: toml::map::Map<String, toml::Value>,
) -> Result<String> {
    let mut doc = toml::map::Map::new();
    doc.insert("common".to_owned(), toml::Value::Table(common.clone()));
    doc.insert("own".to_owned(), toml::Value::Table(own));
    toml::to_string_pretty(&toml::Value::Table(doc)).context("failed to serialize node TOML")
}

fn validate_virtax_config(node: &str, text: &str) -> Result<()> {
    let parsed: Configuration = toml::from_str(text).with_context(|| {
        format!("rendered configuration for node '{node}' is not valid for Virtax")
    })?;
    parsed.check().with_context(|| {
        format!("rendered configuration for node '{node}' failed Virtax checks")
    })?;
    Ok(())
}

#[derive(Serialize)]
struct StorageToml<'a> {
    node: &'a str,
    local: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    chunk: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queues: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    telemetry: Option<&'a TelemetrySpec>,
    target: &'a NvmeTargetSpec,
    pools: &'a BTreeMap<String, NamespacePoolSpec>,
}

fn render_storage_toml(node: &WorkerNode, telemetry: Option<&TelemetrySpec>) -> Result<String> {
    let storage = StorageToml {
        node: &node.name,
        local: &node.storage.local,
        chunk: node.storage.chunk,
        queues: node.storage.queues.map(std::num::NonZero::get),
        telemetry,
        target: &node.storage.target,
        pools: &node.storage.pools,
    };
    toml::to_string_pretty(&storage).with_context(|| {
        format!(
            "failed to serialize storage.toml for worker '{}'",
            node.name
        )
    })
}

fn render_worker_env(node: &WorkerNode) -> Result<String> {
    let mut args = Vec::new();
    args.push("--outside".to_owned());
    args.push(node.outside.clone());
    for stretch in node.resolved_stretches()? {
        args.push("--stretch".to_owned());
        args.push(stretch.to_flag_value());
    }
    Ok(format!("VIRTAX_WORKER_ARGS=\"{}\"\n", args.join(" ")))
}

fn render_ingress_env(node: &IngressNode) -> String {
    if node.edge.is_empty() {
        return "VIRTAX_INGRESS_ARGS=\"\"\n".to_owned();
    }
    let mut args = Vec::new();
    for card in &node.edge {
        args.push("--edge".to_owned());
        args.push(card.clone());
    }
    format!("VIRTAX_INGRESS_ARGS=\"{}\"\n", args.join(" "))
}
