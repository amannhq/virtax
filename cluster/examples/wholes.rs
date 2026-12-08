//! Prints every report that a layer is whole or a point's state kept in a
//! COPY of a node's log, from index FROM (else the start) to what it has
//! committed, alone or in a batch. The first line is the window it read,
//! "from INDEX to INDEX", where a FROM below what the log has purged is
//! raised to its first entry. Then one line each, with its index, who
//! reported it, what it names, and its places ("places N") or "places
//! absent". The places are the report's `made_of`, part of the same decode
//! as the rest of the change, so a reader built at a commit before them sees
//! none. Point it at a copy: opening a log rewrites its housekeeping files.
//!
//! cargo run --release -p virtax-cluster --example wholes -- COPY_OF_LOG [FROM]

use openraft::storage::RaftLogStorage;
use openraft::{EntryPayload, RaftLogReader};
use prost::Message;
use virtax_cluster::proto::{self, change::Change, reported::Reported, stored_layer_name::Name};

fn shown(reported: &proto::Reported) -> Option<String> {
    let what = match reported.reported.as_ref()? {
        Reported::Whole(layer) => match layer.name.as_ref() {
            Some(Name::Disk(name)) => format!("whole disk layer {name}"),
            Some(Name::Memory(name)) => format!("whole memory layer {name}"),
            Some(Name::State(point)) => format!("whole state of {point}"),
            None => String::from("whole of nothing"),
        },
        Reported::Kept(point) => format!("kept state of {point}"),
        _ => return None,
    };
    let places = reported.made_of.as_ref().map_or_else(
        || String::from("places absent"),
        |of| format!("places {}", of.places.len()),
    );
    Some(format!("by {} {what} {places}", reported.by))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let Some(log) = args.next() else {
        return Err(std::io::Error::other("wholes COPY_OF_LOG [FROM]"));
    };
    let from: u64 = args
        .next()
        .map(|from| from.parse().map_err(std::io::Error::other))
        .transpose()?
        .unwrap_or(0);
    let mut log = virtax_cluster::raft::Log::open(std::path::Path::new(&log))?;
    let first = log
        .get_log_state()
        .await?
        .last_purged_log_id
        .map_or(0, |id| id.index + 1);
    let mut at = from.max(first);
    let Some(committed) = log.read_committed().await?.map(|id| id.index) else {
        println!("from {at} to nothing: the log has committed nothing");
        return Ok(());
    };
    match at <= committed {
        true => println!("from {at} to {committed}"),
        false => println!("from {at} to {committed}: nothing to read"),
    }
    while at <= committed {
        let to = (at + 256).min(committed + 1);
        let entries = log.try_get_log_entries(at..to).await?;
        if entries.is_empty() {
            break;
        }
        for entry in &entries {
            let EntryPayload::Normal(proposal) = &entry.payload else {
                continue;
            };
            let change =
                proto::Change::decode(proposal.change.as_slice()).map_err(std::io::Error::other)?;
            let reports = match change.change {
                Some(Change::Reported(reported)) => vec![reported],
                Some(Change::ReportedMany(many)) => many.reports,
                _ => Vec::new(),
            };
            for line in reports.iter().filter_map(shown) {
                println!("{} {line}", entry.log_id.index);
            }
        }
        at = to;
    }
    Ok(())
}
