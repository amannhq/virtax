//! Whether this build takes in what a node keeps. Given a COPY of a node's
//! keep (state.sqlite and log/, in the directory the node's configuration
//! names: the packaged defaults are /var/lib/virtax/control for control and
//! /var/lib/virtax/worker for a worker), it copies the copy once more into a
//! scratch directory of its own and opens that the way a node opens its keep
//! at start (`Log::open`, then `Machine::open`, which takes in the kept state
//! and replays the log after it), so that nothing is ever written into the
//! copy it was given: every file of the copy is hashed before and after, and
//! a difference fails it. Run it as the user the node runs as; root only
//! where the keep is root's.
//!
//! It prints, for the kept state, the replay base and a snapshot set aside,
//! the rows taken in of each kind, or the refusal in the node's words with
//! every key replaced by its length; whether this build, replaying the log
//! from the replay base, comes to the state the node kept; how many entries
//! the start replayed; what a control node and what a worker or an ingress
//! node does at start (a control node refuses a held state, the others start
//! held up); and last, the kinds of the state no state it read has
//! a row of, which the run did not exercise. It never prints a row, a key, a
//! name, a secret or a certificate: counts, lengths, indexes and the names
//! of fields only. The node's own words are printed as they are only where
//! they carry no key by construction (why a build is held up on rules or on
//! a change it does not know, and the errors of opening the files); the
//! words of a state that is not taken in, kept or set aside, are rebuilt
//! from their typed refusal with each key replaced by its length.
//!
//!   takes_in [--strict] COPY [SCRATCH]
//!   takes_in copy LIVE OUT    a copy of a running node's keep: state.sqlite
//!                             by VACUUM INTO, then log/ file by file
//!
//! Exit 0 when the kept state is taken in, the start opens and is not held
//! up, the replay from the base comes to the kept state, and the copy is
//! unchanged; 1 otherwise. A replay from the base that cannot be done (no
//! base, or a log that does not hold every entry from it to the kept state)
//! is said and fails it only with --strict: a node never purges past its
//! replay base, but a keep can lawfully have none.

#![allow(dead_code, reason = "the test reaches the same calls")]

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use openraft::RaftLogReader;
use openraft::storage::RaftLogStorage;
use sha2::{Digest, Sha256};
use virtax_cluster::apply::{Outcome, apply_to};
use virtax_cluster::proto;
use virtax_cluster::raft::{Log, Machine};
use virtax_cluster::state::{State, Unreadable, Untaken};

/// The rows of every repeated and map field of a whole agreed state written
/// out, by field name, and 1 or 0 for a singular one: counted as records of
/// each field number, without reading a row.
pub fn rows(whole: &[u8]) -> BTreeMap<&'static str, usize> {
    let mut counts: BTreeMap<&'static str, usize> = proto::STATE_FIELDS
        .iter()
        .map(|(name, _)| (*name, 0))
        .collect();
    let mut left = whole;
    while !left.is_empty() {
        let Ok((number, wire)) = prost::encoding::decode_key(&mut left) else {
            break;
        };
        if let Some((name, _)) = proto::STATE_FIELDS.iter().find(|(_, n)| *n == number) {
            *counts.entry(name).or_default() += 1;
        }
        if prost::encoding::skip_field(wire, number, &mut left, Default::default()).is_err() {
            break;
        }
    }
    counts
}

fn length(key: &str) -> String {
    format!("<a key of {} bytes>", key.len())
}

/// `unread` with every key replaced by its length.
fn redacted(unread: &Unreadable) -> Unreadable {
    match unread {
        Unreadable::Rows(Untaken::SameKey { field, key }) => Unreadable::Rows(Untaken::SameKey {
            field,
            key: length(key),
        }),
        Unreadable::Rows(Untaken::Clash {
            field,
            key,
            index,
            holder,
        }) => Unreadable::Rows(Untaken::Clash {
            field,
            key: length(key),
            index,
            holder: length(holder),
        }),
        Unreadable::Rows(Untaken::NoKey { field }) => Unreadable::Rows(Untaken::NoKey { field }),
        Unreadable::Bytes(error) => Unreadable::Bytes(error.clone()),
        Unreadable::Wire { field, wire } => Unreadable::Wire { field, wire: *wire },
    }
}

/// The node's own words for a kept state it does not take in
/// (`Machine::open`), with every key replaced by its length.
pub fn words(unread: &Unreadable) -> String {
    format!(
        "the kept state cannot be read: {}; it is not opened, and a person must look at it",
        redacted(unread)
    )
}

/// The node's own words for why it is held up on a snapshot set aside that
/// does not read (`Machine::open`), with every key replaced by its length.
pub fn held_words(unread: &Unreadable) -> String {
    format!("the snapshot: {}", redacted(unread))
}

fn files(under: &Path, into: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(under)? {
        let path = entry?.path();
        if path.is_dir() {
            files(&path, into)?;
        } else {
            into.push(path);
        }
    }
    Ok(())
}

/// Every file under `under` by its path below it, with its SHA-256.
pub fn hashes(under: &Path) -> io::Result<BTreeMap<PathBuf, String>> {
    let mut found = Vec::new();
    files(under, &mut found)?;
    found
        .into_iter()
        .map(|path| {
            let bytes = std::fs::read(&path)?;
            let hash = Sha256::digest(&bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            Ok((path.strip_prefix(under).expect("below").to_owned(), hash))
        })
        .collect()
}

fn copied(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            copied(&path, &target)?;
        } else {
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

fn index_of(applied: &str) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(applied)
        .ok()?
        .get("index")?
        .as_u64()
}

/// Which of the states a keep holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Which {
    Kept,
    Base,
    Aside,
}

impl std::fmt::Display for Which {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Kept => "kept",
            Self::Base => "replay base",
            Self::Aside => "set aside",
        })
    }
}

/// One state the keep holds: where it was at and its bytes.
struct Held {
    what: Which,
    at: Option<u64>,
    bytes: Vec<u8>,
}

fn held(sqlite: &Path) -> io::Result<Vec<Held>> {
    let connection = rusqlite::Connection::open_with_flags(
        sqlite,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(io::Error::other)?;
    let mut found = Vec::new();
    for (what, query) in [
        (Which::Kept, "SELECT applied, state FROM kept"),
        (Which::Base, "SELECT applied, state FROM replay_base"),
        (Which::Aside, "SELECT meta, snapshot FROM set_aside"),
    ] {
        let Ok(mut statement) = connection.prepare(query) else {
            continue;
        };
        let row = statement
            .query_row([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .ok();
        if let Some((applied, bytes)) = row {
            let at = if what == Which::Aside {
                serde_json::from_str::<serde_json::Value>(&applied)
                    .ok()
                    .and_then(|meta| meta.get("last_log_id")?.get("index")?.as_u64())
            } else {
                index_of(&applied)
            };
            found.push(Held { what, at, bytes });
        }
    }
    Ok(found)
}

/// What became of the replay from the replay base to the kept state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromBase {
    /// It came to the state the node kept.
    Same,
    /// It came to another state.
    Differs,
    /// It could not be done: no base before the kept state, or a log purged
    /// past it.
    NotDone,
}

/// What a node of a kind does at start with the keep, by this build's code:
/// `Cluster::start` refuses a held state on a control node only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Starts {
    Opens,
    OpensHeld,
    Refuses,
}

/// The line that says what each kind of node does at start.
fn by_kind(control: Starts, learner: Starts) -> String {
    let said = |starts: Starts| match starts {
        Starts::Opens => "starts",
        Starts::OpensHeld => {
            "starts held up, and applies no change until a build that can follow it runs"
        }
        Starts::Refuses => "does not start",
    };
    format!(
        "by node kind: a control node {}; a worker or an ingress node {}",
        said(control),
        said(learner)
    )
}

/// What the start of this build made of a keep.
#[derive(Debug)]
pub struct Report {
    pub lines: Vec<String>,
    /// The rows of each state the keep holds that is taken in, by field.
    pub rows_of: BTreeMap<Which, BTreeMap<&'static str, usize>>,
    /// The rows of the state the start came to, by field.
    pub started: Option<BTreeMap<&'static str, usize>>,
    /// The words of each state not taken in.
    pub refused: Vec<String>,
    /// Why the start is held up, as printed.
    pub held_up: Option<String>,
    pub from_base: FromBase,
    pub replayed: u64,
    /// What a control node, and a worker or an ingress node, does at start.
    pub control: Starts,
    pub learner: Starts,
    /// The kinds no state read has a row of.
    pub never: Vec<&'static str>,
    /// Whether every file of the copy has the hash it had before.
    pub unchanged: bool,
    pub failed: bool,
}

impl Report {
    fn say(&mut self, line: String) {
        println!("{line}");
        self.lines.push(line);
    }
}

fn counted(report: &mut Report, what: &str, rows: &BTreeMap<&'static str, usize>) {
    let line: Vec<String> = rows
        .iter()
        .filter(|(_, n)| **n > 0)
        .map(|(name, n)| format!("{name} {n}"))
        .collect();
    report.say(format!("{what}: rows: {}", line.join(", ")));
}

/// Takes in the keep at `copy` through a copy of it under `scratch`. With
/// `strict`, a replay from the base that cannot be done fails it.
pub async fn take_in(copy: &Path, scratch: &Path, strict: bool) -> io::Result<Report> {
    let mut report = Report {
        lines: Vec::new(),
        rows_of: BTreeMap::new(),
        started: None,
        refused: Vec::new(),
        held_up: None,
        from_base: FromBase::NotDone,
        replayed: 0,
        control: Starts::Refuses,
        learner: Starts::Refuses,
        never: Vec::new(),
        unchanged: false,
        failed: false,
    };
    let before = hashes(copy)?;
    report.say(format!("the copy holds {} files", before.len()));
    let own = scratch.join("keep");
    if own.exists() {
        std::fs::remove_dir_all(&own)?;
    }
    copied(copy, &own)?;
    let states = held(&own.join("state.sqlite"))?;
    let mut decoded = BTreeMap::new();
    let mut unread = BTreeMap::new();
    let mut seen: BTreeSet<&'static str> = BTreeSet::new();
    for state in &states {
        match State::decode(&state.bytes) {
            Ok(taken) => {
                let rows = rows(&taken.encode());
                seen.extend(rows.iter().filter(|(_, n)| **n > 0).map(|(k, _)| *k));
                counted(
                    &mut report,
                    &format!("{} at {:?}", state.what, state.at),
                    &rows,
                );
                report.rows_of.insert(state.what, rows);
                decoded.insert(state.what, taken);
            }
            Err(refusal) => {
                let said = match state.what {
                    Which::Aside => format!(
                        "the snapshot set aside cannot be read: {}",
                        redacted(&refusal)
                    ),
                    Which::Kept | Which::Base => words(&refusal),
                };
                report.say(format!("{} at {:?}: REFUSED: {said}", state.what, state.at));
                report.refused.push(said);
                if state.what == Which::Kept {
                    report.failed = true;
                }
                unread.insert(state.what, refusal);
            }
        }
    }
    let at_of = |which: Which| states.iter().find(|s| s.what == which).and_then(|s| s.at);
    let (kept_at, base_at, aside_at) =
        (at_of(Which::Kept), at_of(Which::Base), at_of(Which::Aside));
    let mut log = Log::open(&own.join("log"))?;
    let log_state = log.get_log_state().await?;
    let purged = log_state.last_purged_log_id.map(|id| id.index);
    let last = log_state.last_log_id.map(|id| id.index);
    let committed = log.read_committed().await?.map(|id| id.index);
    report.say(format!(
        "the log: purged to {purged:?}, last {last:?}, committed {committed:?}"
    ));
    // This build replaying the log from the replay base to the kept state
    // must come to the state the node kept.
    let not_done = match (
        base_at,
        kept_at,
        decoded.get(&Which::Base),
        decoded.get(&Which::Kept),
    ) {
        (None, ..) => Some(String::from("the keep has no replay base")),
        (Some(base), Some(kept), Some(from), Some(to)) if base < kept => {
            let wanted = kept - base;
            let entries = if purged.is_some_and(|purged| purged > base) {
                Vec::new()
            } else {
                log.try_get_log_entries(base + 1..=kept)
                    .await
                    .unwrap_or_default()
            };
            let holds = entries.len() as u64 == wanted
                && entries
                    .first()
                    .is_some_and(|entry| entry.log_id.index == base + 1);
            if !holds {
                Some(format!(
                    "the log (purged to {purged:?}) does not hold every entry from the replay base at {base} to the kept state at {kept}"
                ))
            } else {
                let mut state = from.clone();
                let (mut done, mut refused) = (0u64, 0u64);
                for entry in entries {
                    if let openraft::EntryPayload::Normal(proposal) = entry.payload {
                        let change =
                            <proto::Change as prost::Message>::decode(proposal.change.as_slice())
                                .map_err(io::Error::other)?;
                        match apply_to(&mut state, change) {
                            Outcome::Done(_) => done += 1,
                            Outcome::Refused(_) => refused += 1,
                        }
                    }
                }
                let same = state == *to;
                report.from_base = if same {
                    FromBase::Same
                } else {
                    FromBase::Differs
                };
                report.say(format!(
                    "replayed from the replay base at {base} to the kept state at {kept}: {done} done, {refused} refused; the state the node kept: {}",
                    if same { "the same" } else { "DIFFERS" }
                ));
                if !same {
                    let (now, then) = (rows(&state.encode()), rows(&to.encode()));
                    for (name, n) in &now {
                        if then.get(name) != Some(n) {
                            report.say(format!("  {name}: {n} replayed, {} kept", then[name]));
                        }
                    }
                    report.failed = true;
                }
                None
            }
        }
        (Some(base), Some(kept), Some(_), Some(_)) => Some(format!(
            "the replay base at {base} is not before the kept state at {kept}"
        )),
        _ => Some(String::from(
            "the replay base or the kept state is not taken in",
        )),
    };
    if let Some(why) = not_done {
        report.say(format!("replay from the base: NOT DONE: {why}"));
        if strict {
            report.failed = true;
        }
    }
    if unread.contains_key(&Which::Kept) {
        report.say(String::from(
            "the start: not tried, since the kept state the node would read is refused",
        ));
    } else {
        // The only words of `Machine::open` that carry a key are those of a
        // kept state that does not read, which is not tried here: what it
        // can say is about the files.
        match Machine::open(&own.join("state.sqlite"), &mut log).await {
            Ok(machine) => {
                let shared = machine.shared();
                let current = shared.current();
                let at = current.at.0;
                // A snapshot set aside that this build can follow is
                // installed at the start, which then replays from it.
                let installed = decoded.contains_key(&Which::Aside) && shared.held().is_none();
                let from = if installed { aside_at } else { kept_at };
                report.replayed = at.saturating_sub(from.unwrap_or(0));
                report.say(format!(
                    "the start: opened at {at}, {} entries replayed after the state it started from at {from:?}",
                    report.replayed
                ));
                if let Some(why) = shared.held() {
                    // Held up on a snapshot set aside that does not read is
                    // said in the words of that refusal, keys replaced; every
                    // other hold is on rules or a kind of change, with no key.
                    let said = match unread.get(&Which::Aside) {
                        Some(refusal) => held_words(refusal),
                        None => why,
                    };
                    report.say(format!("the start: HELD UP: {said}"));
                    report.held_up = Some(said);
                    report.failed = true;
                    report.learner = Starts::OpensHeld;
                } else {
                    report.control = Starts::Opens;
                    report.learner = Starts::Opens;
                }
                let started = rows(&current.state.encode());
                seen.extend(started.iter().filter(|(_, n)| **n > 0).map(|(k, _)| *k));
                counted(&mut report, "the start", &started);
                report.started = Some(started);
            }
            Err(error) => {
                report.say(format!("the start: REFUSED: {error}"));
                report.failed = true;
            }
        }
    }
    let line = by_kind(report.control, report.learner);
    report.say(line);
    drop(log);
    std::fs::remove_dir_all(&own)?;
    let after = hashes(copy)?;
    report.unchanged = after == before;
    if report.unchanged {
        report.say(format!(
            "the copy is unchanged: {} files, the same SHA-256 each",
            after.len()
        ));
    } else {
        report.say(String::from("THE COPY CHANGED"));
        report.failed = true;
    }
    report.never = proto::STATE_FIELDS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| !seen.contains(name))
        .collect();
    report.say(format!(
        "kinds with no row in any state read (not exercised): {}",
        if report.never.is_empty() {
            String::from("none")
        } else {
            report.never.join(", ")
        }
    ));
    Ok(report)
}

/// A copy of the keep of a running node: state.sqlite by `VACUUM INTO`,
/// which writes one consistent state of it from a read-only connection, then
/// log/ file by file. The log is copied after the state, so that it holds
/// every entry the copied state was kept at; a log purged past it meanwhile
/// is said when the copy is taken in, and the copy is then taken again.
pub fn copy_live(live: &Path, out: &Path) -> io::Result<()> {
    std::fs::create_dir_all(out)?;
    let from = rusqlite::Connection::open_with_flags(
        live.join("state.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(io::Error::other)?;
    let into = out.join("state.sqlite");
    if into.exists() {
        std::fs::remove_file(&into)?;
    }
    from.execute(
        "VACUUM INTO ?1",
        [into
            .to_str()
            .ok_or_else(|| io::Error::other("a path that is not UTF-8"))?],
    )
    .map_err(io::Error::other)?;
    drop(from);
    let listed = |at: &Path| -> io::Result<Vec<(PathBuf, u64)>> {
        let mut found = Vec::new();
        files(at, &mut found)?;
        let mut sized = found
            .into_iter()
            .map(|path| Ok((path.clone(), std::fs::metadata(&path)?.len())))
            .collect::<io::Result<Vec<_>>>()?;
        sized.sort();
        Ok(sized)
    };
    for attempt in 1..=5 {
        let log = out.join("log");
        if log.exists() {
            std::fs::remove_dir_all(&log)?;
        }
        let before = listed(&live.join("log"))?;
        match copied(&live.join("log"), &log) {
            Ok(()) if listed(&live.join("log"))? == before => {
                println!(
                    "copied: state.sqlite by VACUUM INTO, log/ with {} files",
                    before.len()
                );
                return Ok(());
            }
            _ => println!("the log changed while it was copied (attempt {attempt}); again"),
        }
    }
    Err(io::Error::other(
        "the log kept changing while it was copied: take the copy again",
    ))
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let strict = args.iter().any(|arg| arg == "--strict");
    let rest: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|arg| *arg != "--strict")
        .collect();
    let failed = match rest.as_slice() {
        ["copy", live, out] => copy_live(Path::new(live), Path::new(out)).map(|()| false),
        [copy] => take_in(
            Path::new(copy),
            &std::env::temp_dir().join(format!("takes-in-{}", std::process::id())),
            strict,
        )
        .await
        .map(|report| report.failed),
        [copy, scratch] => take_in(Path::new(copy), Path::new(scratch), strict)
            .await
            .map(|report| report.failed),
        _ => Err(io::Error::other(
            "takes_in [--strict] COPY [SCRATCH] | takes_in copy LIVE OUT",
        )),
    };
    match failed {
        Ok(false) => {}
        Ok(true) => std::process::exit(1),
        Err(error) => {
            eprintln!("takes_in: {error}");
            std::process::exit(1);
        }
    }
}
