//! The networks, and what the cluster's public side holds: the address
//! ranges the ingress nodes hold, the public ports and gateways taken from
//! them, and the nodes that answer DNS.

use virtax_machine::proto as model;

use super::kinds::Feeds;
use super::table::{Field, Kind, NoIndexes};
use crate::proto;

/// The networks machines' nets are on, by id: a create puts its network
/// last, an update writes it in place and a remove takes it out
/// (`apply::create_network`, `apply::remove_network`).
pub struct Networks;

impl Field for Networks {
    const FIELD: &'static str = "networks";
    type Key = String;
    type Row = model::Network;
}

impl Kind for Networks {
    type Indexes = NoIndexes;

    fn key(row: &model::Network) -> String {
        row.id.clone()
    }
}

/// The address ranges, by name, as the ingress nodes hold them: never taken
/// out. A hold writes a known range in place and puts a new one last, and
/// the addresses a range lists as held stay in the order they were held
/// (`apply::hold_addresses`).
pub struct Ranges;

impl Field for Ranges {
    const FIELD: &'static str = "ranges";
    type Key = String;
    type Row = proto::Range;
}

impl Kind for Ranges {
    type Indexes = NoIndexes;

    fn key(row: &proto::Range) -> String {
        row.name.clone()
    }
}

/// The public ports, by id: an allocation puts its port last, the changes of
/// a port write it in place, and a release takes it out
/// (`apply::public`).
pub struct Ports;

crate::index!(
    /// A port by the machine it sends to.
    pub PortByMachine on Ports: String = |port: &proto::PublicPort| port
        .to
        .as_ref()
        .map(|to| to.machine.clone())
);
crate::indexes!(pub PortIndexes for Ports { PortByMachine });

impl Field for Ports {
    const FIELD: &'static str = "ports";
    type Key = String;
    type Row = proto::PublicPort;
}

impl Kind for Ports {
    type Indexes = PortIndexes;

    fn key(row: &proto::PublicPort) -> String {
        row.id.clone()
    }
}

/// The SSH gateways, by the id of their gateway, with the sealed private
/// half of their host key: a create puts its gateway last, the changes of a
/// gateway and of its keys write it in place, and a remove takes it out
/// (`apply::public`). A row without its gateway has no key.
pub struct Gateways;

crate::index!(
    /// A gateway by the machine it lands on.
    pub GatewayByMachine on Gateways: String = |kept: &proto::KeptGateway| kept
        .gateway
        .as_ref()
        .and_then(|gateway| gateway.to.clone())
);
crate::index!(
    /// A gateway by the id of each SSH key it lets in.
    pub GatewayByKey on Gateways: String = |kept: &proto::KeptGateway| kept
        .gateway
        .iter()
        .flat_map(|gateway| gateway.keys.iter())
        .map(|key| key.id.clone())
);
crate::indexes!(pub GatewayIndexes for Gateways { GatewayByMachine, GatewayByKey });

impl Field for Gateways {
    const FIELD: &'static str = "gateways";
    type Key = String;
    type Row = proto::KeptGateway;
}

impl Kind for Gateways {
    type Indexes = GatewayIndexes;

    fn key(row: &proto::KeptGateway) -> String {
        row.gateway
            .as_ref()
            .map(|gateway| gateway.id.clone())
            .unwrap_or_default()
    }

    fn keyed(row: &proto::KeptGateway) -> bool {
        row.gateway.is_some()
    }
}

/// The nodes that answer DNS, by node, each with the name and address it
/// answers on: a hold takes a node's row out and puts it last when it
/// answers, and a node that leaves takes its row out
/// (`apply::hold_addresses`, `apply::leave`).
pub struct Listeners;

impl Field for Listeners {
    const FIELD: &'static str = "listeners";
    type Key = String;
    type Row = proto::Listener;
}

impl Kind for Listeners {
    type Indexes = NoIndexes;

    fn key(row: &proto::Listener) -> String {
        row.node.clone()
    }
}

impl Feeds for Networks {}

impl Feeds for Ranges {}

impl Feeds for Ports {}

impl Feeds for Gateways {}

impl Feeds for Listeners {}
