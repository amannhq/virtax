use virtax_network_maps::{Address, Block, Egress, MOST_RULES, Rule, protocol, verdict};

use crate::packet::Packet;

pub const NO_PORT: u32 = u32::MAX;

pub struct Leaving {
    pub destination: Address,
    pub protocol: u8,
    pub port: u32,
}

impl Leaving {
    pub fn of(packet: &Packet) -> Self {
        Self {
            destination: packet.ip.destination,
            protocol: packet.ip.protocol,
            port: packet.ports().map_or(NO_PORT, |ports| {
                u32::from(u16::from_be_bytes(ports.destination))
            }),
        }
    }
}

/// A net without its verdict yet lets nothing out: it is never let out
/// before its rules are there.
pub fn allows(egress: Option<&Egress>, leaving: &Leaving) -> bool {
    let Some(egress) = egress else {
        return false;
    };
    match egress.verdict {
        verdict::EVERYTHING => true,
        verdict::RULES => first_match(egress, leaving),
        _ => false,
    }
}

fn first_match(egress: &Egress, leaving: &Leaving) -> bool {
    let count = usize::from(egress.count);
    let mut at = 0;
    while at < MOST_RULES && at < count {
        let rule = &egress.rules[at];
        if matches(rule, leaving) {
            return rule.allow != 0;
        }
        at += 1;
    }
    true
}

fn matches(rule: &Rule, leaving: &Leaving) -> bool {
    within(leaving.destination, &rule.block)
        && (rule.protocol == protocol::ANY || rule.protocol == leaving.protocol)
        && ports(rule, leaving.port)
}

fn within(address: Address, block: &Block) -> bool {
    let mask = u32::from_ne_bytes(block.mask);
    u32::from_ne_bytes(address) & mask == u32::from_ne_bytes(block.address) & mask
}

fn ports(rule: &Rule, port: u32) -> bool {
    if rule.first == 0 && rule.last == u16::MAX {
        return true;
    }
    port != NO_PORT && u32::from(rule.first) <= port && port <= u32::from(rule.last)
}
