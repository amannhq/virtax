//! The keeper killed at any instant: a keep, or the raise's first fill. Each
//! test runs this test binary again as a child that keeps or fills until it
//! is killed with SIGKILL at a random instant, then opens what it left.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use openraft::type_config::alias::{CommittedLeaderIdOf, LogIdOf};
use openraft::vote::RaftLeaderId;

use super::super::keeper::{Keeper, KeptAt};
use super::super::{Accounts, State};
use super::account;
use super::keys::Seeded;
use crate::proto;
use crate::raft::Types;

/// Where the child keeps, when this binary runs as one.
const CHILD: &str = "VIRTAX_KEEPER_KILLED_AT";

/// How many times each test kills a child.
const KILLS: usize = 24;

/// How many rows the fill writes: three of its writes.
const FILLED: usize = 25_000;

/// How many times the fill's test kills a child: each kill is followed by a
/// fill and a read of every row, which a loaded machine makes slow.
const FILL_KILLS: usize = 8;

/// How long a child may run, at most: one that runs longer is killed and
/// the test fails, so that it never stands still.
const CHILD_RUNS: Duration = Duration::from_secs(300);

fn at(index: u64) -> KeptAt {
    KeptAt {
        applied: Some(LogIdOf::<Types>::new(
            CommittedLeaderIdOf::<Types>::new(1, 1),
            index,
        )),
        membership: Default::default(),
    }
}

fn start() -> State {
    State::from(proto::State {
        rules: 5,
        ..Default::default()
    })
}

/// The state after `keeps` keeps of [`keeping_until_killed`]: one account
/// more each.
fn kept_after(keeps: u64) -> State {
    let mut state = start();
    for n in 1..=keeps {
        let Ok(_) = state.put::<Accounts>(account(&format!("k{n:08}"), "d", 1));
    }
    state.take_touched();
    state
}

fn filled() -> State {
    let mut state = start();
    for n in 0..FILLED {
        let Ok(_) = state.put::<Accounts>(account(&format!("f{n:08}"), "d", 2));
    }
    state.take_touched();
    state
}

/// Runs the test `name` of this binary as a child keeping at `place`, its
/// output read line by line.
fn child(name: &str, place: &Path) -> Child {
    Command::new(std::env::current_exe().expect("this test binary"))
        .args([
            name,
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, place)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the child starts")
}

/// Waits for `running` to end, killing it and failing when it runs past
/// [`CHILD_RUNS`].
fn ended(running: &mut Child) {
    let started = Instant::now();
    loop {
        if running.try_wait().expect("looked at").is_some() {
            return;
        }
        if started.elapsed() > CHILD_RUNS {
            let _ = running.kill();
            let _ = running.wait();
            panic!("a child ran past {CHILD_RUNS:?} and was killed");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn place() -> Option<PathBuf> {
    std::env::var_os(CHILD).map(PathBuf::from)
}

#[test]
#[ignore = "the child of a_keep_killed_at_any_instant_reopens_at_a_keep_it_said_or_the_next"]
fn keeping_until_killed() {
    let Some(place) = place() else {
        return;
    };
    let mut keeper = Keeper::open(&place).expect("a store");
    let mut state = start();
    state.take_touched();
    let mut n = 0;
    loop {
        n += 1;
        let Ok(_) = state.put::<Accounts>(account(&format!("k{n:08}"), "d", 1));
        let touched = state.take_touched();
        keeper.keep(&at(n), &touched, &state).expect("kept");
        println!("kept {n}");
    }
}

/// Point 1's proof: a keep killed at any instant leaves the store at the
/// last keep it said was kept, or at the one it was making, whole: never a
/// part of one, never older.
#[test]
fn a_keep_killed_at_any_instant_reopens_at_a_keep_it_said_or_the_next() {
    let mut seeded = Seeded(41);
    for kill in 0..KILLS {
        let dir = tempfile::tempdir().expect("a directory");
        let place = dir.path().join("state");
        let mut running = child("state::tests::killed::keeping_until_killed", &place);
        let said = BufReader::new(running.stdout.take().expect("its output"));
        let reading = std::thread::spawn(move || {
            let mut acknowledged = 0;
            for line in said.lines() {
                let Ok(line) = line else { break };
                if let Some(n) = line.strip_prefix("kept ") {
                    acknowledged = n.parse().expect("a number");
                }
            }
            acknowledged
        });
        std::thread::sleep(Duration::from_millis(50 + seeded.below(400)));
        running.kill().expect("killed");
        ended(&mut running);
        let acknowledged: u64 = reading.join().expect("every line it said, read");
        let keeper = Keeper::open(&place).expect("opens after the kill");
        let Some((kept_at, kept)) = keeper.read().expect("reads") else {
            assert_eq!(acknowledged, 0, "kill {kill}: holds nothing after a keep");
            continue;
        };
        let holds = kept_at.applied.as_ref().map_or(0, |id| id.index);
        assert!(
            holds == acknowledged || holds == acknowledged + 1,
            "kill {kill}: holds keep {holds}, keep {acknowledged} was said kept"
        );
        assert_eq!(kept_at, at(holds), "kill {kill}");
        assert!(
            kept == kept_after(holds),
            "kill {kill}: the state at keep {holds}, whole"
        );
    }
}

#[test]
#[ignore = "the child of a_fill_killed_at_any_instant_leaves_no_store_or_the_whole_one"]
fn filling_until_killed() {
    let Some(place) = place() else {
        return;
    };
    let state = filled();
    println!("filling");
    Keeper::fill(&place, &at(7), &state).expect("filled");
    println!("filled");
}

/// Point 5's proof for the store: the raise's first fill killed at any
/// instant leaves either no store at its place, and a fill made again over
/// what it left reads whole, or the whole store: never a store holding a
/// part of the state.
#[test]
fn a_fill_killed_at_any_instant_leaves_no_store_or_the_whole_one() {
    let state = filled();
    let whole = {
        let dir = tempfile::tempdir().expect("a directory");
        let place = dir.path().join("state");
        let started = Instant::now();
        let mut running = child("state::tests::killed::filling_until_killed", &place);
        ended(&mut running);
        started.elapsed()
    };
    let mut seeded = Seeded(43);
    let span = u64::try_from(whole.as_millis()).unwrap_or(u64::MAX).max(1);
    for kill in 0..FILL_KILLS {
        let dir = tempfile::tempdir().expect("a directory");
        let place = dir.path().join("state");
        let mut running = child("state::tests::killed::filling_until_killed", &place);
        std::thread::sleep(Duration::from_millis(seeded.below(span)));
        running.kill().expect("killed");
        ended(&mut running);
        let keeper = if crate::raft::made::finished(&place).expect("looked") {
            Keeper::open(&place).expect("a store at its place opens")
        } else {
            Keeper::fill(&place, &at(7), &state).expect("a fill again over what was left")
        };
        let (kept_at, kept) = keeper
            .read()
            .expect("reads")
            .unwrap_or_else(|| panic!("kill {kill}: a store at its place holds a position"));
        assert_eq!(kept_at, at(7), "kill {kill}");
        assert!(kept == state, "kill {kill}: the whole state");
    }
}
