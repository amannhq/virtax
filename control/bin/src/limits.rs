use std::net::{Ipv4Addr, Ipv6Addr};

use tonic::{Code, Status};
use virtax_cluster::proto::{Malformed, RecordKind};
use virtax_machine::proto::{AddressBlocks, Device, Egress, OverLimit, device, egress, over_limit};

use crate::failure;

const RULES: usize = 32;
const FROM: usize = 16;

fn over(what: over_limit::What) -> Status {
    failure::failure(
        Code::InvalidArgument,
        "a name, a label or a tag is longer than it may be, or there are too many of something",
        "virtax.machine.OverLimit",
        &OverLimit { what: what as i32 },
    )
}

pub fn rules(egress: Option<&Egress>) -> Result<(), Status> {
    match egress.and_then(|egress| egress.egress.as_ref()) {
        Some(egress::Egress::Rules(rules)) if rules.rules.len() > RULES => {
            Err(over(over_limit::What::Rules))
        }
        _ => Ok(()),
    }
}

pub fn devices<'a>(devices: impl IntoIterator<Item = &'a Device>) -> Result<(), Status> {
    devices
        .into_iter()
        .try_for_each(|device| match &device.kind {
            Some(device::Kind::Net(net)) => rules(net.egress.as_ref()),
            _ => Ok(()),
        })
}

pub fn from(from: Option<&AddressBlocks>) -> Result<(), Status> {
    match from {
        Some(from) if from.blocks.len() > FROM => Err(over(over_limit::What::From)),
        _ => Ok(()),
    }
}

fn name(value: &str) -> bool {
    let value = value.strip_suffix('.').unwrap_or(value);
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
}

fn fits(kind: RecordKind, value: &str) -> bool {
    match kind {
        RecordKind::A => value.parse::<Ipv4Addr>().is_ok(),
        RecordKind::Aaaa => value.parse::<Ipv6Addr>().is_ok(),
        RecordKind::Cname => name(value),
        RecordKind::Txt => true,
        RecordKind::Mx => value.split_once(' ').is_some_and(|(preference, exchange)| {
            preference.parse::<u16>().is_ok() && name(exchange.trim())
        }),
        RecordKind::Caa => {
            let mut parts = value.splitn(3, ' ');
            matches!(
                (parts.next(), parts.next(), parts.next()),
                (Some(flags), Some(tag), Some(text))
                    if flags.parse::<u8>().is_ok()
                        && !tag.is_empty()
                        && tag.bytes().all(|byte| byte.is_ascii_alphanumeric())
                        && text.len() >= 2 && text.starts_with('"') && text.ends_with('"')
            )
        }
    }
}

pub fn values(kind: RecordKind, values: &[String]) -> Result<(), Status> {
    let wrong = values.iter().find(|value| !fits(kind, value));
    match (kind, wrong) {
        (RecordKind::Cname, _) if values.len() > 1 => {
            Err(malformed("a cname record has one value"))
        }
        (_, Some(value)) => Err(malformed(&format!(
            "{value:?} is not a value of a {} record",
            kind.as_str_name()
        ))),
        _ => Ok(()),
    }
}

fn malformed(what: &str) -> Status {
    failure::failure(
        Code::InvalidArgument,
        what,
        "virtax.cluster.Malformed",
        &Malformed {
            what: what.to_owned(),
        },
    )
}
