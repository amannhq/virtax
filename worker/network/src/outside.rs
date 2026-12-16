use std::fmt::Write as _;
use std::io::Write as _;
use std::net::Ipv4Addr;
use std::process::{Command, Stdio};

use tracing::debug;

use crate::{CardName, Error};

const TABLE: &str = "ip virtax-net";

pub(crate) fn keep(card: &CardName) -> Result<(), Error> {
    nft(&format!(
        "table {TABLE} {{\n\
         \tset nets {{ type ipv4_addr; }}\n\
         \tchain out {{ type nat hook postrouting priority srcnat; policy accept; }}\n\
         }}\n\
         flush chain {TABLE} out\n\
         add rule {TABLE} out oifname \"{card}\" ip saddr @nets masquerade\n"
    ))
}

pub(crate) fn translate(addresses: impl IntoIterator<Item = Ipv4Addr>) -> Result<(), Error> {
    let mut ruleset = format!("flush set {TABLE} nets\n");
    let mut elements = String::new();
    for address in addresses {
        let separator = if elements.is_empty() { "" } else { ", " };
        write!(elements, "{separator}{address}").map_err(|_| Error::Nft(String::new()))?;
    }
    if !elements.is_empty() {
        writeln!(ruleset, "add element {TABLE} nets {{ {elements} }}")
            .map_err(|_| Error::Nft(String::new()))?;
    }
    nft(&ruleset)
}

pub(crate) fn remove() -> Result<(), Error> {
    nft(&format!("table {TABLE} {{}}\ndelete table {TABLE}\n"))
}

/// How many times nft was run, for the tests to see when it is not.
#[cfg(test)]
pub(crate) static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn nft(ruleset: &str) -> Result<(), Error> {
    #[cfg(test)]
    RUN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let failed = |error: std::io::Error| Error::Nft(error.to_string());
    let mut child = Command::new("nft")
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    child
        .stdin
        .take()
        .ok_or_else(|| Error::Nft("nft took no input".to_owned()))?
        .write_all(ruleset.as_bytes())
        .map_err(failed)?;
    let output = child.wait_with_output().map_err(failed)?;
    if !output.status.success() {
        return Err(Error::Nft(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    debug!(
        lines = ruleset.lines().count(),
        "nftables brought up to date"
    );
    Ok(())
}
