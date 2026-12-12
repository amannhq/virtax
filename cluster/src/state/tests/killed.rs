//! The keeper killed at any instant: a keep, or the raise's first fill. Each
//! test runs this test binary again as a child that keeps or fills until it
//! is killed with SIGKILL at a random instant, then opens what it left.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc;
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

/// How many times the keep's test kills a child: each kill lands after a
/// number of keeps said, drawn up to [`KEEPS_BEFORE`], so few kills reach
/// across the keeps whatever the machine's load.
const KILLS: usize = 12;

/// The most keeps a child says before it is killed.
const KEEPS_BEFORE: u64 = 40;

/// How many rows the fill writes: three of its writes.
const FILLED: usize = 25_000;

/// How many times the fill's test kills a child: each kill lands inside the
/// fill (after the child says it starts it), and is followed by a fill and a
/// read of every row.
const FILL_KILLS: usize = 6;

/// How many times one fill kill is made again with a new child when it
/// found the fill finished: each time within the shorter span that child's
/// own fill took (to its "filled", or to the kill that found it finished).
const LATE_AGAIN: usize = 4;

/// How long a child may run, or be waited for, at most: past it the child is
/// killed and the test fails, so that it never stands still.
const CHILD_RUNS: Duration = Duration::from_secs(120);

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

/// Each line the child says, sent as it is said; the channel closes when
/// the child's output does. The child's first words follow the harness's
/// "test ... " on its line, so they are looked for at a line's end.
fn lines(said: ChildStdout) -> mpsc::Receiver<String> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(said).lines() {
            let Ok(line) = line else { break };
            if send.send(line).is_err() {
                break;
            }
        }
    });
    receive
}

/// Waits until the child says a line for which `enough` holds, failing past
/// [`CHILD_RUNS`] or when its output ends first.
fn until(said: &mpsc::Receiver<String>, running: &mut Child, mut enough: impl FnMut(&str) -> bool) {
    let started = Instant::now();
    loop {
        match said.recv_timeout(Duration::from_millis(100)) {
            Ok(line) if enough(&line) => return,
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                panic!("the child ended before it said what was waited for")
            }
        }
        if started.elapsed() > CHILD_RUNS {
            let _ = running.kill();
            let _ = running.wait();
            panic!("a child said nothing awaited for {CHILD_RUNS:?} and was killed");
        }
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
/// part of one, never older. Each kill waits for a drawn number of keeps to
/// be said and lands a few milliseconds later, inside the keeps.
#[test]
fn a_keep_killed_at_any_instant_reopens_at_a_keep_it_said_or_the_next() {
    let mut seeded = Seeded(41);
    let mut reached = 0;
    for kill in 0..KILLS {
        let dir = tempfile::tempdir().expect("a directory");
        let place = dir.path().join("state");
        let mut running = child("state::tests::killed::keeping_until_killed", &place);
        let said = lines(running.stdout.take().expect("its output"));
        let target = 1 + seeded.below(KEEPS_BEFORE);
        let mut acknowledged = 0;
        until(&said, &mut running, |line| {
            if let Some(n) = line.rsplit_once("kept ").map(|(_, n)| n) {
                acknowledged = n.parse().expect("a number");
            }
            acknowledged >= target
        });
        std::thread::sleep(Duration::from_millis(seeded.below(20)));
        running.kill().expect("killed");
        ended(&mut running);
        for line in said.iter() {
            if let Some(n) = line.rsplit_once("kept ").map(|(_, n)| n) {
                acknowledged = n.parse().expect("a number");
            }
        }
        let keeper = Keeper::open(&place).expect("opens after the kill");
        let (kept_at, kept) = keeper.read().expect("reads").unwrap_or_else(|| {
            panic!("kill {kill}: holds nothing after keep {acknowledged} was said")
        });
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
        reached = reached.max(acknowledged);
    }
    assert!(
        reached >= KEEPS_BEFORE / 2,
        "the kills reach into the keeps: the furthest was after keep {reached}"
    );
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

/// Waits up to `wait` for the child to say it filled; how long after
/// `filling` it did, when it did.
fn filled_within(
    said: &mpsc::Receiver<String>,
    filling: Instant,
    wait: Duration,
) -> Option<Duration> {
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match said.recv_timeout(left) {
            Ok(line) if line.ends_with("filled") => return Some(filling.elapsed()),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

/// Point 5's proof for the store: the raise's first fill killed at any
/// instant leaves either no store at its place, and a fill made again over
/// what it left reads whole, or the whole store: never a store holding a
/// part of the state. Each kill lands inside the fill: after its child says
/// it starts, at a drawn instant of the shortest fill seen yet. A kill that
/// finds the fill finished gives that child's own, shorter, time, and is
/// made again with a new child ([`LATE_AGAIN`] times at most), so a slow
/// first fill on a loaded machine cannot put every kill after its fill.
/// Every child's store, late or not, is read whole.
#[test]
fn a_fill_killed_at_any_instant_leaves_no_store_or_the_whole_one() {
    let state = filled();
    let mut span = {
        let dir = tempfile::tempdir().expect("a directory");
        let place = dir.path().join("state");
        let mut running = child("state::tests::killed::filling_until_killed", &place);
        let said = lines(running.stdout.take().expect("its output"));
        until(&said, &mut running, |line| line.ends_with("filling"));
        let started = Instant::now();
        until(&said, &mut running, |line| line.ends_with("filled"));
        let took = started.elapsed();
        ended(&mut running);
        took
    };
    let mut seeded = Seeded(43);
    let mut cut_off = 0;
    let mut late = 0;
    for kill in 0..FILL_KILLS {
        for again in 0..=LATE_AGAIN {
            let dir = tempfile::tempdir().expect("a directory");
            let place = dir.path().join("state");
            let mut running = child("state::tests::killed::filling_until_killed", &place);
            let said = lines(running.stdout.take().expect("its output"));
            until(&said, &mut running, |line| line.ends_with("filling"));
            let filling = Instant::now();
            let millis = u64::try_from(span.as_millis()).unwrap_or(u64::MAX).max(1);
            let wait = Duration::from_millis(seeded.below(millis));
            let finished = filled_within(&said, filling, wait);
            let killed_after = filling.elapsed();
            running.kill().expect("killed");
            ended(&mut running);
            let unfinished = !crate::raft::made::finished(&place).expect("looked");
            let keeper = if unfinished {
                cut_off += 1;
                Keeper::fill(&place, &at(7), &state).expect("a fill again over what was left")
            } else {
                Keeper::open(&place).expect("a store at its place opens")
            };
            let (kept_at, kept) = keeper
                .read()
                .expect("reads")
                .unwrap_or_else(|| panic!("kill {kill}: a store at its place holds a position"));
            assert_eq!(kept_at, at(7), "kill {kill}");
            assert!(kept == state, "kill {kill}: the whole state");
            if unfinished || again == LATE_AGAIN {
                break;
            }
            late += 1;
            span = span.min(finished.unwrap_or(killed_after));
        }
    }
    eprintln!("fill kills: {cut_off} of {FILL_KILLS} left it unfinished, {late} made again");
    assert!(
        cut_off * 2 >= FILL_KILLS,
        "the kills reach into the fill: {cut_off} of {FILL_KILLS} left it unfinished ({late} landed after their fill and were made again)"
    );
}
