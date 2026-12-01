use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::NonZeroU16;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub const DEFAULT_RELEASE_URL: &str = "https://storage.googleapis.com/virtax-releases";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterSpec {
    #[serde(default)]
    pub release: ReleaseSpec,
    #[serde(default)]
    pub cluster: ClusterConfig,
    #[serde(default)]
    pub control: Vec<ControlNode>,
    #[serde(default)]
    pub worker: Vec<WorkerNode>,
    #[serde(default)]
    pub ingress: Vec<IngressNode>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseSpec {
    /// Base HTTPS URL of the GCS bucket/prefix hosting `releases/<version>/...`
    #[serde(default = "default_release_url")]
    pub url: String,
    /// Release version to install, or `"latest"` to follow `releases/latest`
    #[serde(default = "latest")]
    pub version: String,
}

impl Default for ReleaseSpec {
    fn default() -> Self {
        Self {
            url: default_release_url(),
            version: latest(),
        }
    }
}

fn default_release_url() -> String {
    DEFAULT_RELEASE_URL.to_owned()
}

fn latest() -> String {
    "latest".to_owned()
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterConfig {
    /// Overlay CIDR for machines (defaults to Virtax's 10.64.0.0/10)
    pub addresses: Option<String>,
    /// Upstream DNS servers for machines (e.g. ["1.1.1.1", "8.8.8.8"])
    #[serde(default = "default_name_servers")]
    pub name_servers: Vec<String>,
    /// Public address ranges for ports and hosts
    #[serde(default)]
    pub ranges: Vec<toml::Value>,
    /// Optional public API hostname config (`[cluster.api]`)
    pub api: Option<toml::Value>,
    /// Optional public console hostname config (`[cluster.console]`)
    pub console: Option<toml::Value>,
    /// Optional OIDC sign-in provider (`[cluster.sign_in]`)
    pub sign_in: Option<toml::Value>,
    /// Optional certificate issuers (`[[cluster.issuers]]`); if omitted, a self-signed CA issuer `"default"` is generated
    #[serde(default)]
    pub issuers: Vec<toml::Value>,
    /// Name of the default certificate issuer (defaults to `"default"` when no custom issuers are supplied)
    pub default_issuer: Option<String>,
    /// Optional host services (`[[cluster.host_services]]`)
    #[serde(default)]
    pub host_services: Vec<toml::Value>,
    /// Optional guest services (`[[cluster.guest_services]]`)
    #[serde(default)]
    pub guest_services: Vec<toml::Value>,
}

fn default_name_servers() -> Vec<String> {
    vec!["1.1.1.1".to_owned(), "8.8.8.8".to_owned()]
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlNode {
    pub name: String,
    /// SSH target (e.g. "ubuntu@10.20.63.10" or an ~/.ssh/config alias)
    pub ssh: String,
    /// Cluster-reachable IP/address for this control node
    pub at: String,
    /// Listen IP for control plane ports (defaults to `at`)
    pub listen: Option<IpAddr>,
    /// Console HTTP listen socket (defaults to `<listen>:7480`)
    pub console_listen: Option<SocketAddr>,
}

impl ControlNode {
    pub fn listen_ip(&self) -> Result<IpAddr> {
        match self.listen {
            Some(ip) => Ok(ip),
            None => self.at.parse::<IpAddr>().with_context(|| {
                format!(
                    "control node '{}' must set `listen` when `at` ({:?}) is not an IP address",
                    self.name, self.at
                )
            }),
        }
    }

    pub fn console_listen_addr(&self) -> Result<SocketAddr> {
        match self.console_listen {
            Some(addr) => Ok(addr),
            None => Ok(SocketAddr::new(self.listen_ip()?, 7480)),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerNode {
    pub name: String,
    pub ssh: String,
    /// Underlay IPv4 address for this worker
    pub at: Ipv4Addr,
    /// Listen IP (defaults to `at`)
    pub listen: Option<IpAddr>,
    /// Outbound network interface for VM egress NAT (e.g. "eth0", "ens3")
    pub outside: String,
    /// Spare capacity reserved by worker (defaults to 2)
    pub spare: Option<u32>,
    /// Pool byte stretches assigned to this worker (e.g. ["pool-1:0:549755813888"])
    pub stretches: Vec<String>,
    /// NVMe-oF storage configuration
    pub storage: WorkerStorageSpec,
}

impl WorkerNode {
    pub fn listen_ip(&self) -> IpAddr {
        self.listen.unwrap_or(IpAddr::V4(self.at))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerStorageSpec {
    /// Local write cache directory on the worker (defaults to `/var/lib/virtax/storage`)
    #[serde(default = "default_storage_local")]
    pub local: String,
    pub chunk: Option<u64>,
    pub queues: Option<NonZeroU16>,
    pub target: NvmeTargetSpec,
    pub pools: BTreeMap<String, NamespacePoolSpec>,
}

fn default_storage_local() -> String {
    "/var/lib/virtax/storage".to_owned()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NvmeTargetSpec {
    pub paths: Vec<SocketAddr>,
    pub subsystem: String,
    pub host_nqn: String,
    pub host_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NamespacePoolSpec {
    pub nguid: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngressNode {
    pub name: String,
    pub ssh: String,
    pub at: String,
    pub listen: Option<IpAddr>,
    /// Outside addresses/CIDRs served by this ingress node
    pub addresses: Vec<String>,
    /// Optional authoritative DNS listener on this ingress node
    pub dns: Option<IngressDnsSpec>,
    /// Optional network interfaces to attach edge eBPF programs to (`--edge`)
    #[serde(default)]
    pub edge: Vec<String>,
}

impl IngressNode {
    pub fn listen_ip(&self) -> Result<IpAddr> {
        match self.listen {
            Some(ip) => Ok(ip),
            None => self.at.parse::<IpAddr>().with_context(|| {
                format!(
                    "ingress node '{}' must set `listen` when `at` ({:?}) is not an IP address",
                    self.name, self.at
                )
            }),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IngressDnsSpec {
    pub address: String,
    pub name: String,
}

impl ClusterSpec {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("invalid cluster spec in {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let spec: Self = toml::from_str(text).context("failed to parse TOML")?;
        spec.validate()?;
        Ok(spec)
    }

    pub fn validate(&self) -> Result<()> {
        let url = self.release.url.trim();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            bail!(
                "release.url must be an http:// or https:// URL (got {:?})",
                self.release.url
            );
        }
        if self.release.version.trim().is_empty() {
            bail!("release.version cannot be empty");
        }

        if self.control.len() != 1 && self.control.len() != 3 {
            bail!(
                "cluster must define 1 or 3 [[control]] nodes (got {})",
                self.control.len()
            );
        }

        let mut names = BTreeSet::new();
        for node in &self.control {
            check_unique_name(&mut names, &node.name, "control")?;
            check_non_empty(&node.ssh, "control.ssh", &node.name)?;
            check_non_empty(&node.at, "control.at", &node.name)?;
            node.console_listen_addr()?;
        }

        for node in &self.worker {
            check_unique_name(&mut names, &node.name, "worker")?;
            check_non_empty(&node.ssh, "worker.ssh", &node.name)?;
            check_non_empty(&node.outside, "worker.outside", &node.name)?;
            if node.outside.chars().any(char::is_whitespace) {
                bail!(
                    "worker '{}' outside interface {:?} cannot contain whitespace",
                    node.name,
                    node.outside
                );
            }
            if node.stretches.is_empty() {
                bail!("worker '{}' must declare at least one stretch", node.name);
            }
            if node.storage.target.paths.is_empty() {
                bail!(
                    "worker '{}' storage.target.paths must contain at least one NVMe-oF endpoint",
                    node.name
                );
            }
            check_uuid_hex(
                &node.storage.target.host_id,
                "storage.target.host_id",
                &node.name,
            )?;
            if let Some(chunk) = node.storage.chunk
                && (chunk == 0 || !chunk.is_multiple_of(4096))
            {
                bail!(
                    "worker '{}' storage.chunk ({chunk}) must be a non-zero multiple of 4096",
                    node.name
                );
            }
            if node.storage.pools.is_empty() {
                bail!(
                    "worker '{}' must configure at least one NVMe namespace pool under storage.pools",
                    node.name
                );
            }
            for (pool_name, pool) in &node.storage.pools {
                check_uuid_hex(
                    &pool.nguid,
                    &format!("storage.pools.{pool_name}.nguid"),
                    &node.name,
                )?;
            }
            for stretch in &node.stretches {
                validate_stretch(&node.name, stretch, &node.storage.pools)?;
            }
        }

        for node in &self.ingress {
            check_unique_name(&mut names, &node.name, "ingress")?;
            check_non_empty(&node.ssh, "ingress.ssh", &node.name)?;
            check_non_empty(&node.at, "ingress.at", &node.name)?;
            node.listen_ip()?;
            if node.addresses.is_empty() {
                bail!(
                    "ingress '{}' must list at least one outside address in `addresses`",
                    node.name
                );
            }
            for card in &node.edge {
                if card.is_empty() || card.chars().any(char::is_whitespace) {
                    bail!(
                        "ingress '{}' edge interface {:?} must be non-empty without whitespace",
                        node.name,
                        card
                    );
                }
            }
        }

        Ok(())
    }
}

fn check_unique_name(names: &mut BTreeSet<String>, name: &str, role: &str) -> Result<()> {
    if name.trim().is_empty() {
        bail!("{role} node name cannot be empty");
    }
    if name.chars().any(char::is_whitespace) {
        bail!("{role} node name {name:?} cannot contain whitespace");
    }
    if !names.insert(name.to_owned()) {
        bail!("duplicate node name {name:?}");
    }
    Ok(())
}

fn check_non_empty(value: &str, field: &str, node: &str) -> Result<()> {
    if value.trim().is_empty() {
        bail!("{field} for node '{node}' cannot be empty");
    }
    Ok(())
}

fn check_uuid_hex(value: &str, field: &str, node: &str) -> Result<()> {
    let hex_len = value.bytes().filter(|b| *b != b'-').count();
    let valid_hex = value
        .bytes()
        .filter(|b| *b != b'-')
        .all(|b| b.is_ascii_hexdigit());
    if hex_len != 32 || !valid_hex {
        bail!(
            "{field} for worker '{node}' must be 32 hex digits (with or without dashes), got {value:?}"
        );
    }
    Ok(())
}

fn validate_stretch(
    node: &str,
    stretch: &str,
    pools: &BTreeMap<String, NamespacePoolSpec>,
) -> Result<()> {
    if stretch.chars().any(char::is_whitespace) {
        bail!("worker '{node}' stretch {stretch:?} cannot contain whitespace");
    }
    let mut parts = stretch.split(':');
    let (Some(pool), Some(from), Some(to), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("worker '{node}' stretch {stretch:?} must have format POOL:FROM:TO (in bytes)");
    };
    if !pools.contains_key(pool) {
        bail!("worker '{node}' stretch {stretch:?} references unknown pool {pool:?}");
    }
    let from: u64 = from
        .parse()
        .with_context(|| format!("worker '{node}' stretch {stretch:?} has invalid start byte"))?;
    let to: u64 = to
        .parse()
        .with_context(|| format!("worker '{node}' stretch {stretch:?} has invalid end byte"))?;
    if to <= from {
        bail!("worker '{node}' stretch {stretch:?} must have end > start");
    }
    Ok(())
}
