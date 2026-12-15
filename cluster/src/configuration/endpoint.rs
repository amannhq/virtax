//! A worker's endpoint in an EVPN fabric, as its own configuration gives it
//! under `[own.evpn]`, and every way it can be wrong that the configuration
//! alone tells.

use std::collections::BTreeSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr};
use std::num::NonZeroU32;

use serde::Deserialize;

use crate::apply::public::Block;

/// What `[own.evpn]` says, as it is written: read whole by [`EvpnSaid::endpoint`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvpnSaid {
    #[serde(rename = "as", default, deserialize_with = "whole")]
    number: Option<Written<i64>>,
    #[serde(default, deserialize_with = "text")]
    endpoint: Option<Written<String>>,
    #[serde(default)]
    links: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Written<T> {
    As(T),
    Otherwise,
}

fn whole<'de, D: serde::Deserializer<'de>>(into: D) -> Result<Option<Written<i64>>, D::Error> {
    Ok(Some(match toml::Value::deserialize(into)? {
        toml::Value::Integer(number) => Written::As(number),
        _ => Written::Otherwise,
    }))
}

fn text<'de, D: serde::Deserializer<'de>>(into: D) -> Result<Option<Written<String>>, D::Error> {
    Ok(Some(match toml::Value::deserialize(into)? {
        toml::Value::String(text) => Written::As(text),
        _ => Written::Otherwise,
    }))
}

/// The number a fabric knows one of its routing peers by: 1 to 4294967295.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AsNumber(NonZeroU32);

impl AsNumber {
    pub fn get(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for AsNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// One of a host's network cards, as the host names it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Link(String);

impl Link {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A host's endpoint in an EVPN fabric.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvpnConfig {
    pub number: AsNumber,
    pub endpoint: Ipv4Addr,
    pub links: Vec<Link>,
}

/// Why a configuration does not describe an endpoint in a fabric. The last
/// two are told only on the host itself.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotAnEndpoint {
    #[error("no AS number is given")]
    AsMissing,
    #[error("the AS number is not a whole number from 1 to 4294967295")]
    AsNotANumber,
    #[error("no endpoint address is given")]
    EndpointMissing,
    #[error("the endpoint is not one IPv4 address: a name, a block or an IPv6 address is none")]
    EndpointNotAnAddress,
    #[error(
        "the endpoint is the address the node itself is reached at, which is on a card and cannot also be the host's own in the fabric"
    )]
    EndpointIsTheNode,
    #[error("the endpoint lies within the addresses the cluster gives machines")]
    EndpointInAddresses,
    #[error("no link is given")]
    LinksMissing,
    #[error("the link {0} is named twice")]
    LinkTwice(Link),
    #[error("the host has no card named {0}")]
    LinkNotThere(Link),
    #[error(
        "the card {0} is a member of a bond or of a bridge, or carries the address the node is reached at: it cannot be a link of its own to the fabric"
    )]
    LinkInUse(Link),
}

impl NotAnEndpoint {
    /// The failure's reason name, as the spec spells it.
    pub fn why(&self) -> &'static str {
        match self {
            Self::AsMissing => "as-missing",
            Self::AsNotANumber => "as-not-a-number",
            Self::EndpointMissing => "endpoint-missing",
            Self::EndpointNotAnAddress => "endpoint-not-an-address",
            Self::EndpointIsTheNode => "endpoint-is-the-node",
            Self::EndpointInAddresses => "endpoint-in-addresses",
            Self::LinksMissing => "links-missing",
            Self::LinkTwice(_) => "link-twice",
            Self::LinkNotThere(_) => "link-not-there",
            Self::LinkInUse(_) => "link-in-use",
        }
    }

    pub fn link(&self) -> Option<&Link> {
        match self {
            Self::LinkTwice(link) | Self::LinkNotThere(link) | Self::LinkInUse(link) => Some(link),
            _ => None,
        }
    }
}

impl EvpnSaid {
    /// The endpoint this says, judged against the address the node is
    /// reached at and the block of addresses the cluster gives machines.
    pub fn endpoint(&self, node: &str, machines: &str) -> Result<EvpnConfig, NotAnEndpoint> {
        let number = match &self.number {
            None => return Err(NotAnEndpoint::AsMissing),
            Some(Written::As(number)) => u32::try_from(*number)
                .ok()
                .and_then(NonZeroU32::new)
                .map(AsNumber)
                .ok_or(NotAnEndpoint::AsNotANumber)?,
            Some(Written::Otherwise) => return Err(NotAnEndpoint::AsNotANumber),
        };
        let endpoint: Ipv4Addr = match &self.endpoint {
            None => return Err(NotAnEndpoint::EndpointMissing),
            Some(Written::As(text)) => text
                .parse()
                .map_err(|_| NotAnEndpoint::EndpointNotAnAddress)?,
            Some(Written::Otherwise) => return Err(NotAnEndpoint::EndpointNotAnAddress),
        };
        if node.parse::<IpAddr>() == Ok(IpAddr::V4(endpoint)) {
            return Err(NotAnEndpoint::EndpointIsTheNode);
        }
        if Block::parse(machines).is_some_and(|block| block.contains(IpAddr::V4(endpoint))) {
            return Err(NotAnEndpoint::EndpointInAddresses);
        }
        if self.links.is_empty() {
            return Err(NotAnEndpoint::LinksMissing);
        }
        let mut named = BTreeSet::new();
        let links = self
            .links
            .iter()
            .map(|link| {
                let link = Link(link.clone());
                if named.insert(link.clone()) {
                    Ok(link)
                } else {
                    Err(NotAnEndpoint::LinkTwice(link))
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(EvpnConfig {
            number,
            endpoint,
            links,
        })
    }
}

#[cfg(test)]
mod tests;
