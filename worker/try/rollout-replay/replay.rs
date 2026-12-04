//! worker/try/rollout's replay step, for a build whose cluster crate has no `replay` example of its own: the same
//! replay (cluster/examples/replay.rs) written against the public raft API, so that it builds at older commits
//! too. It brings a COPY of a node's keep from its replay base (else its kept state) to everything its log
//! committed, by this build's rules, writes the state to OUT and prints "from F at N bytes B". It refuses a log
//! purged past where it starts, and a copy this build is held up on. Never point it at a keep a node uses: it
//! writes the base over the kept state.
//!
//! cargo run --release -p virtax-cluster --example replay -- COPY OUT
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
    let keep = std::path::PathBuf::from(keep);
    let mut log = virtax_cluster::raft::Log::open(&keep.join("log"))?;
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
    let machine = virtax_cluster::raft::Machine::open(&keep.join("state.sqlite"), &mut log).await?;
    if let Some(why) = machine.shared().held() {
        return Err(std::io::Error::other(format!("held up: {why}")));
    }
    let current = machine.shared().current();
    let encoded = current.state.encode_to_vec();
    std::fs::write(&out, &encoded)?;
    println!(
        "from {} at {} bytes {}",
        from.map_or_else(|| String::from("the start"), |from| from.to_string()),
        current.at.0,
        encoded.len()
    );
    Ok(())
}
