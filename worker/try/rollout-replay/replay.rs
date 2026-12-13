//! worker/try/rollout's replay step, for a build whose own `replay` example takes no UPTO (older than the replay
//! of the row store): the same replay (cluster/examples/replay.rs) written against the public raft API, so that it
//! builds at older commits too. It brings a COPY of a node's keep from its replay base (else its kept state; from
//! rules 5 from the row store state.rows, which the node's own open reads) to everything its log committed, or to
//! UPTO, by this build's rules, writes the state to OUT and prints "from F at N bytes B". Held up on the copy, it
//! writes the state it was held up on, prints "held at N bytes B: WHY" and exits 2. It refuses a log purged past
//! where it starts. From the row store it cannot read the store's position through the public API, so it cannot
//! see a log purged past it: the gate's other build, which can, runs on the same copy. Never point it at a keep a
//! node uses: it writes the base over the kept state.
//!
//! cargo run --release -p virtax-cluster --example replay -- COPY OUT [UPTO]
use openraft::RaftLogReader;
use openraft::storage::RaftLogStorage;
use prost::Message;

fn index_of(applied: String) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(&applied)
        .ok()
        .and_then(|value| value.get("index").and_then(serde_json::Value::as_u64))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(keep), Some(out)) = (args.next(), args.next()) else {
        return Err(std::io::Error::other("replay COPY_OF_KEEP OUT"));
    };
    let upto = args.next().map(|upto| upto.parse::<u64>().map_err(std::io::Error::other)).transpose()?;
    let keep = std::path::PathBuf::from(keep);
    let mut log = virtax_cluster::raft::Log::open(&keep.join("log"))?;
    if keep.join("state.rows").join("version").exists() {
        stopped_at(&mut log, upto).await?;
        return opened(&keep, &mut log, &out, String::from("the row store")).await;
    }
    let purged = log.get_log_state().await?.last_purged_log_id.map(|id| id.index);
    let connection = rusqlite::Connection::open(keep.join("state.sqlite")).map_err(std::io::Error::other)?;
    let kept = connection
        .query_row("SELECT applied FROM kept", [], |row| row.get::<_, String>(0))
        .ok()
        .and_then(index_of);
    let base = connection
        .query_row("SELECT applied FROM replay_base", [], |row| row.get::<_, String>(0))
        .ok()
        .and_then(index_of)
        .filter(|base| purged.is_none_or(|purged| purged <= *base))
        .filter(|base| kept.is_some_and(|kept| *base <= kept));
    let from = match base {
        Some(base) => {
            connection
                .execute(
                    "UPDATE kept SET applied = b.applied, membership = b.membership, state = b.state
                     FROM (SELECT applied, membership, state FROM replay_base) AS b",
                    [],
                )
                .map_err(std::io::Error::other)?;
            Some(base)
        }
        None => kept,
    };
    drop(connection);
    if let Some(purged) = purged
        && from.is_none_or(|from| purged > from)
    {
        return Err(std::io::Error::other(format!(
            "the log is purged up to {purged}, past the kept state at {from:?}: nothing can be replayed"
        )));
    }
    if let Some(committed) = log.read_committed().await?.map(|id| id.index) {
        let next = from.map_or(0, |from| from + 1);
        if committed >= next && log.try_get_log_entries(next..next + 1).await?.is_empty() {
            return Err(std::io::Error::other(format!(
                "the log lacks entry {next}, the one after the kept state: nothing can be replayed"
            )));
        }
    }
    if let (Some(upto), Some(from)) = (upto, from)
        && from > upto
    {
        return Err(std::io::Error::other(format!("the copy starts at {from}, past {upto}, where the replay was asked to stop")));
    }
    stopped_at(&mut log, upto).await?;
    let from = from.map_or_else(|| String::from("the start"), |from| from.to_string());
    opened(&keep, &mut log, &out, from).await
}

/// Commits the copy's log no further than UPTO, so that the open replays to it.
async fn stopped_at(log: &mut virtax_cluster::raft::Log, upto: Option<u64>) -> std::io::Result<()> {
    let Some(upto) = upto else { return Ok(()) };
    if log.read_committed().await?.is_some_and(|id| id.index > upto) {
        let stop = log
            .try_get_log_entries(upto..=upto)
            .await?
            .first()
            .map(|entry| entry.log_id)
            .ok_or_else(|| std::io::Error::other(format!("the log lacks entry {upto}")))?;
        log.save_committed(Some(stop)).await?;
    }
    Ok(())
}

/// Opens the copy as a node does, which replays its log, and writes the state.
async fn opened(
    keep: &std::path::Path,
    log: &mut virtax_cluster::raft::Log,
    out: &str,
    from: String,
) -> std::io::Result<()> {
    let machine = virtax_cluster::raft::Machine::open(&keep.join("state.sqlite"), log).await?;
    let held = machine.shared().held();
    let current = machine.shared().current();
    let encoded = current.state.encode_to_vec();
    std::fs::write(out, &encoded)?;
    match held {
        Some(why) => {
            println!("held at {} bytes {}: {why}", current.at.0, encoded.len());
            std::process::exit(2)
        }
        None => {
            println!("from {from} at {} bytes {}", current.at.0, encoded.len());
            Ok(())
        }
    }
}
