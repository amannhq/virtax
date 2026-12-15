use std::fmt::Write as _;
use std::net::Ipv4Addr;

use virtax_network_maps::VXLAN_PORT;

use crate::{CardName, Error, outside};

const TABLE: &str = "inet virtax-fabric";

/// Keeps the host's links to the fabric for what is the fabric's own: a
/// wrapped packet is taken only by a link and from an address reached by one,
/// nothing is passed on through a link either way, and what the endpoint
/// sends leaves by a link or not at all. Written whole, in one transaction.
///
/// What passes through is judged by each link's name and by the index of
/// the card that has that name now, `indexes`: a link renamed while the
/// table stands passes nothing on, by its index, until the table is written
/// again from what the links are then.
pub(crate) fn keep(endpoint: Ipv4Addr, links: &[CardName], indexes: &[u32]) -> Result<(), Error> {
    let mut names = String::new();
    for link in links {
        let separator = if names.is_empty() { "" } else { ", " };
        write!(names, "{separator}\"{link}\"").map_err(|_| Error::Nft(String::new()))?;
    }
    let mut by_index = String::new();
    if !indexes.is_empty() {
        let list = indexes
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        write!(
            by_index,
            "\t\tiif {{ {list} }} drop\n\t\toif {{ {list} }} drop\n"
        )
        .map_err(|_| Error::Nft(String::new()))?;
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
         {by_index}\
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

/// Says in the log when the host's own rules drop what comes in by default
/// and none of them lets the fabric's wrapped packets in: the worker touches
/// no rule of the host's, so the honest path is then dropped too. Reads
/// only.
pub(crate) fn look_at_the_hosts_rules() {
    let Ok(listed) = std::process::Command::new("nft")
        .args(["list", "ruleset"])
        .output()
    else {
        return;
    };
    let listed = String::from_utf8_lossy(&listed.stdout);
    let theirs: Vec<&str> = listed
        .split("\ntable ")
        .filter(|table| {
            !table
                .trim_start_matches("table ")
                .starts_with("inet virtax-fabric")
        })
        .collect();
    let drops = theirs.iter().any(|table| {
        table
            .lines()
            .any(|line| line.contains("hook input") && line.contains("policy drop"))
    });
    let lets_in = theirs
        .iter()
        .any(|table| table.contains(&format!("dport {VXLAN_PORT}")));
    if drops && !lets_in {
        tracing::warn!(
            port = VXLAN_PORT,
            "the host's own rules drop what comes in, and none lets in what the fabric wraps: let in UDP {VXLAN_PORT}, the sessions with the switches and the checks of the links on the links to the fabric, or nothing of the fabric is taken"
        );
    }
}
