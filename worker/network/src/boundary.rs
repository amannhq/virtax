use std::fmt::Write as _;
use std::net::Ipv4Addr;

use virtax_network_maps::VXLAN_PORT;

use crate::{CardName, Error, outside};

const TABLE: &str = "inet virtax-fabric";

/// Keeps the host's links to the fabric for what is the fabric's own: a
/// wrapped packet is taken only by a link and from an address reached by one,
/// nothing is passed on through a link either way, and what the endpoint
/// sends leaves by a link or not at all. Written whole, in one transaction.
pub(crate) fn keep(endpoint: Ipv4Addr, links: &[CardName]) -> Result<(), Error> {
    let mut names = String::new();
    for link in links {
        let separator = if names.is_empty() { "" } else { ", " };
        write!(names, "{separator}\"{link}\"").map_err(|_| Error::Nft(String::new()))?;
    }
    outside::nft(&format!(
        "table {TABLE} {{}}\n\
         delete table {TABLE}\n\
         table {TABLE} {{\n\
         \tchain taken {{\n\
         \t\ttype filter hook input priority filter - 10; policy accept;\n\
         \t\tudp dport {VXLAN_PORT} iifname != {{ {names} }} drop\n\
         \t\tudp dport {VXLAN_PORT} fib saddr oifname != {{ {names} }} drop\n\
         \t}}\n\
         \tchain passed {{\n\
         \t\ttype filter hook forward priority filter - 10; policy accept;\n\
         \t\tiifname {{ {names} }} drop\n\
         \t\toifname {{ {names} }} drop\n\
         \t}}\n\
         \tchain sent {{\n\
         \t\ttype filter hook output priority filter - 10; policy accept;\n\
         \t\tip saddr {endpoint} oifname != {{ {names} }} drop\n\
         \t}}\n\
         }}\n"
    ))
}

pub(crate) fn remove() -> Result<(), Error> {
    outside::nft(&format!("table {TABLE} {{}}\ndelete table {TABLE}\n"))
}
