//! The state a node kept, read from a copy of its keep directory, never from
//! the node's own: the rows of state.rows when that store holds a position
//! (from rules 5), the whole copy in state.sqlite otherwise, as a node at its
//! start chooses. It is written to OUT whole, encoded as state.sqlite's kept
//! row holds it, so that a tool that read that row's bytes reads OUT in its
//! place; one line on standard output says the position, the rules and which
//! of the two it was read from. Run only on a copy: opening the store may
//! make its journal whole.
//!
//!   kept_state KEEP_COPY OUT

use std::path::Path;
use std::process::ExitCode;

use virtax_cluster::state::State;
use virtax_cluster::state::rig::Keeper;

/// The state kept in the store at `rows`, with its position, if the store
/// holds one.
fn from_rows(rows: &Path) -> Result<Option<(Option<u64>, State)>, String> {
    if !rows.is_dir() {
        return Ok(None);
    }
    let keeper =
        Keeper::open(rows).map_err(|error| format!("state.rows cannot be opened: {error}"))?;
    let read = keeper
        .read()
        .map_err(|error| format!("state.rows cannot be read: {error}"))?;
    Ok(read.map(|(at, state)| (at.applied.map(|applied| applied.index), state)))
}

/// The whole copy in the kept row of the state.sqlite at `sqlite`, with its
/// position.
fn from_copy(sqlite: &Path) -> Result<(Option<u64>, Vec<u8>), String> {
    let connection = rusqlite::Connection::open_with_flags(
        sqlite,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| format!("state.sqlite cannot be opened: {error}"))?;
    let (applied, state): (String, Vec<u8>) = connection
        .query_row("SELECT applied, state FROM kept", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .map_err(|error| format!("state.sqlite holds no kept state: {error}"))?;
    let applied: Option<serde_json::Value> = serde_json::from_str(&applied)
        .map_err(|error| format!("the kept position does not read: {error}"))?;
    let index = applied
        .as_ref()
        .and_then(|applied| applied.get("index"))
        .and_then(serde_json::Value::as_u64);
    Ok((index, state))
}

fn kept(keep: &Path, out: &Path) -> Result<String, String> {
    let (applied, whole, from) = match from_rows(&keep.join("state.rows"))? {
        Some((applied, state)) => (applied, state.encode(), "rows"),
        None => {
            let (applied, whole) = from_copy(&keep.join("state.sqlite"))?;
            (applied, whole, "copy")
        }
    };
    let rules = State::decode(&whole)
        .map(|state| virtax_cluster::rules_of(&state))
        .map_err(|error| format!("the kept state does not read: {error}"))?;
    std::fs::write(out, &whole)
        .map_err(|error| format!("{} cannot be written: {error}", out.display()))?;
    Ok(serde_json::json!({ "applied": applied, "rules": rules, "from": from }).to_string())
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let [keep, out] = words.as_slice() else {
        eprintln!("usage: kept_state KEEP_COPY OUT");
        return ExitCode::from(2);
    };
    match kept(Path::new(keep), Path::new(out)) {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("kept_state: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use openraft::type_config::alias::{CommittedLeaderIdOf, LogIdOf};
    use openraft::vote::RaftLeaderId;
    use virtax_cluster::proto;
    use virtax_cluster::raft::Types;
    use virtax_cluster::state::rig::KeptAt;
    use virtax_cluster::state::{State, Volumes};

    use super::*;

    fn volume(name: &str) -> proto::Volume {
        proto::Volume {
            name: String::from(name),
            open: Some(String::from("w1")),
            held: Some(String::from("w1")),
            ..Default::default()
        }
    }

    /// A keep as a node leaves it after the raise: the whole copy in
    /// state.sqlite written one last time at the raise, at 3, with the
    /// volume made before it; the rows in state.rows at 7, with one made
    /// after it too.
    fn raised_keep(dir: &Path) {
        let mut before = State::from(proto::State {
            rules: 5,
            ..Default::default()
        });
        let Ok(_) = before.put::<Volumes>(volume("dsk_before"));
        let connection = rusqlite::Connection::open(dir.join("state.sqlite")).expect("made");
        connection
            .execute_batch(
                "CREATE TABLE kept (one INTEGER PRIMARY KEY CHECK (one = 1), applied TEXT NOT NULL,
                 membership TEXT NOT NULL, state BLOB NOT NULL)",
            )
            .expect("a table");
        connection
            .execute(
                "INSERT INTO kept (one, applied, membership, state) VALUES (1, ?1, '{}', ?2)",
                rusqlite::params![
                    r#"{"leader_id":{"term":1,"node_id":1},"index":3}"#,
                    before.encode()
                ],
            )
            .expect("kept");
        let mut after = before.clone();
        let Ok(_) = after.put::<Volumes>(volume("dsk_after"));
        let mut whole = State::decode(&after.encode()).expect("reads");
        let touched = whole.take_touched();
        let mut keeper = Keeper::open(&dir.join("state.rows")).expect("opens");
        keeper
            .keep(
                &KeptAt {
                    applied: Some(LogIdOf::<Types>::new(
                        CommittedLeaderIdOf::<Types>::new(1, 1),
                        7,
                    )),
                    membership: Default::default(),
                },
                &touched,
                &whole,
            )
            .expect("kept");
    }

    fn names(whole: &[u8]) -> Vec<String> {
        State::decode(whole)
            .expect("reads")
            .table::<Volumes>()
            .in_order()
            .map(|volume| volume.name.clone())
            .collect()
    }

    #[test]
    fn a_keep_raised_to_the_fifth_rules_is_read_from_its_rows_not_the_last_whole_copy() {
        let dir = tempfile::tempdir().expect("a directory");
        raised_keep(dir.path());
        let out = dir.path().join("kept.state");
        let said = kept(dir.path(), &out).expect("read");
        assert_eq!(said, r#"{"applied":7,"from":"rows","rules":5}"#);
        let whole = std::fs::read(&out).expect("written");
        assert_eq!(names(&whole), ["dsk_after", "dsk_before"]);
    }

    #[test]
    fn a_keep_with_no_rows_is_read_from_its_whole_copy() {
        let dir = tempfile::tempdir().expect("a directory");
        raised_keep(dir.path());
        std::fs::remove_dir_all(dir.path().join("state.rows")).expect("removed");
        let out = dir.path().join("kept.state");
        let said = kept(dir.path(), &out).expect("read");
        assert_eq!(said, r#"{"applied":3,"from":"copy","rules":5}"#);
        assert_eq!(
            names(&std::fs::read(&out).expect("written")),
            ["dsk_before"]
        );
    }
}
