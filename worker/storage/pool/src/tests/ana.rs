use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use super::{config, fake, pattern, until};
use crate::command::lock;
use crate::fake::{Fake, NGUID, NGUID_2, Options, Trouble};
use crate::pdu::AnaState::{Change, Inaccessible, NonOptimized, Optimized};
use crate::{Access, Fault, PoolError, PoolVolume};

const SEEN: Duration = Duration::from_secs(8);
const PIECE: usize = 16 << 10;

fn ana(anatt: u8) -> Options {
    Options {
        ana: Some(anatt),
        ..Options::default()
    }
}

fn connect(f: &Fake, connections: usize, timeout: Duration) -> PoolVolume {
    PoolVolume::connect(&config(f.paths.clone(), connections, timeout)).expect("connects")
}

fn connect_to(f: &Fake, nguid: [u8; 16]) -> PoolVolume {
    let mut c = config(f.paths.clone(), 2, Duration::from_secs(2));
    c.nguid = nguid;
    PoolVolume::connect(&c).expect("connects")
}

fn write_pieces(v: &PoolVolume, seed: u64, from: u64, count: u64) {
    for i in from..from + count {
        v.write(i * PIECE as u64, &pattern(seed + i, PIECE))
            .expect("every write succeeds");
    }
}

fn reads_back(v: &PoolVolume, seed: u64, count: u64) {
    for i in 0..count {
        let mut back = vec![0u8; PIECE];
        v.read(i * PIECE as u64, &mut back).expect("reads");
        assert!(back == pattern(seed + i, PIECE), "piece {i} reads back");
    }
}

#[test]
fn only_paths_that_serve_are_sent_to_and_non_optimized_ones_only_while_none_is_optimized() {
    let f = fake(ana(5), 3);
    f.set_access(0, 1, Inaccessible);
    f.set_access(1, 1, NonOptimized);
    let v = connect(&f, 3, Duration::from_secs(2));
    assert_eq!(
        v.size(),
        16 << 20,
        "the size is a serving path's, not the standby's zero"
    );
    write_pieces(&v, 1, 0, 64);
    v.flush().expect("flushes");
    reads_back(&v, 1, 64);
    assert_eq!(
        (
            f.taken(0, 1),
            f.refused(0, 1),
            f.taken(1, 1),
            f.refused(1, 1)
        ),
        (0, 0, 0, 0),
        "neither the inaccessible path nor the non-optimized one is sent anything while one is optimized"
    );
    assert!(f.taken(2, 1) > 0);

    f.set_access(2, 1, Inaccessible);
    let n = Cell::new(64);
    assert!(until(SEEN, || {
        write_pieces(&v, 1, n.get(), 4);
        n.set(n.get() + 4);
        f.taken(1, 1) > 0
    }));
    let before = (f.taken(2, 1), f.refused(2, 1));
    write_pieces(&v, 1, n.get(), 64);
    assert_eq!(
        (f.taken(2, 1), f.refused(2, 1)),
        before,
        "once the change is seen, nothing more is sent to the path that stopped serving"
    );
    assert_eq!(
        (f.taken(0, 1), f.refused(0, 1)),
        (0, 0),
        "an inaccessible path is never sent I/O"
    );
}

#[test]
fn a_command_refused_for_its_path_is_sent_again_without_counting_a_try_whatever_dnr_says() {
    let f = fake(
        Options {
            ana: Some(5),
            ana_dnr: true,
            ..Options::default()
        },
        1,
    );
    let v = connect(&f, 1, Duration::from_secs(2));
    for nth in 1..=7 {
        f.trouble(nth, Trouble::Refuse(0x0303 | (1 << 14)));
    }
    let data = pattern(5, 4096);
    v.write(0, &data)
        .expect("seven refusals for the path's sake are not five tries");
    assert!(f.disk(0, 4096) == data);
}

#[test]
fn after_a_refusal_for_its_path_while_the_path_serves_the_volume_flushes_again() {
    let f = fake(ana(5), 1);
    let v = connect(&f, 1, Duration::from_secs(2));
    v.write(0, &pattern(10, 4096)).expect("writes");
    v.flush().expect("flushes");
    f.trouble(1, Trouble::Refuse(0x0303));
    let start = Instant::now();
    v.write(0, &pattern(10, 4096)).expect("writes");
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "the path is read again at once after the refusal, not at the next keep-alive: {:?}",
        start.elapsed()
    );
    for round in 0..3u64 {
        v.write(round * 4096, &pattern(11 + round, 4096))
            .expect("writes");
        v.flush()
            .unwrap_or_else(|e| panic!("round {round} flushes once the path serves again: {e}"));
    }
}

#[test]
fn a_path_that_refuses_for_ever_while_its_log_says_it_serves_fails_the_command_after_the_transition_time()
 {
    let f = fake(ana(2), 2);
    let v = connect(&f, 2, Duration::from_secs(1));
    v.write(0, &pattern(12, 4096)).expect("writes");
    f.refuse_always(0, 1, Some(0x0302));
    f.refuse_always(1, 1, Some(0x0303));
    let admins = f.state.admins.load(Ordering::SeqCst);
    let start = Instant::now();
    match v.write(0, &pattern(13, 4096)) {
        Err(PoolError::Unavailable(_)) => {}
        other => panic!("expected the command to fail, got {other:?}"),
    }
    let took = start.elapsed();
    assert!(
        took >= Duration::from_secs(2) && took < Duration::from_secs(6),
        "failed after {took:?}, near the two second transition time"
    );
    let set_up = f.state.admins.load(Ordering::SeqCst) - admins;
    assert!(
        set_up <= 64,
        "{set_up} controllers set up while refused, for two connections and two paths: starting again backs off, to about ten times a transition time each"
    );
    f.refuse_always(0, 1, None);
    f.refuse_always(1, 1, None);
    assert!(until(SEEN, || v.write(0, &pattern(14, 4096)).is_ok()));
    assert!(until(SEEN, || v.flush().is_ok()));
}

#[test]
fn a_target_without_asymmetric_access_treats_a_path_refusal_as_before() {
    let f = fake(Options::default(), 2);
    let v = connect(&f, 2, Duration::from_secs(2));
    f.trouble(1, Trouble::Refuse(0x0302 | (1 << 14)));
    match v.write(0, &pattern(6, 4096)) {
        Err(PoolError::Refused(status)) => assert_eq!(status.ana(), Some(Inaccessible)),
        other => panic!("expected the refusal, got {other:?}"),
    }
    f.trouble(1, Trouble::Refuse(0x0302));
    v.write(0, &pattern(6, 4096))
        .expect("retried as any refusal that may be");
    assert_eq!(
        f.state.log_reads.load(Ordering::SeqCst),
        0,
        "the log is never asked for"
    );
    write_pieces(&v, 2, 0, 32);
    assert!(f.taken(0, 1) > 0 && f.taken(1, 1) > 0, "every path is used");
}

#[test]
fn a_change_mid_write_goes_on_through_the_path_that_serves_now_and_unflushed_writes_are_said() {
    let f = fake(ana(5), 2);
    f.set_access(1, 1, Inaccessible);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 3, 0, 16);
    let writers: Vec<_> = (0..4u64)
        .map(|w| {
            let v = v.clone();
            thread::spawn(move || {
                for i in 0..60 {
                    let at = 16 + w * 60 + i;
                    v.write(at * PIECE as u64, &pattern(3 + at, PIECE))
                        .expect("no write fails for the change");
                }
            })
        })
        .collect();
    thread::sleep(Duration::from_millis(20));
    assert_eq!(
        (f.taken(1, 1), f.refused(1, 1)),
        (0, 0),
        "the standby was sent nothing before the change"
    );
    f.set_access(0, 1, Inaccessible);
    f.set_access(1, 1, Optimized);
    for w in writers {
        w.join().expect("the writers finish");
    }
    assert!(
        matches!(v.flush(), Err(PoolError::Unflushed)),
        "writes the path that stopped serving took unflushed are not safe"
    );
    let flushed = (0..3).any(|_| {
        write_pieces(&v, 3, 0, 256);
        v.flush().is_ok()
    });
    assert!(flushed, "written again, the writes flush");
    reads_back(&v, 3, 256);
    assert!(f.taken(1, 1) > 0);
    let before = (f.taken(0, 1), f.refused(0, 1));
    write_pieces(&v, 3, 0, 32);
    assert_eq!(
        (f.taken(0, 1), f.refused(0, 1)),
        before,
        "nothing more goes to the path that stopped serving"
    );
}

#[test]
fn a_change_with_no_path_serving_waits_for_the_transition_time_and_then_fails() {
    let f = fake(ana(3), 2);
    let v = connect(&f, 2, Duration::from_secs(1));
    write_pieces(&v, 4, 0, 4);

    f.set_access(0, 1, Change);
    f.set_access(1, 1, Change);
    let writer = {
        let v = v.clone();
        thread::spawn(move || v.write(0, &pattern(40, PIECE)))
    };
    thread::sleep(Duration::from_millis(1500));
    f.set_access(1, 1, Optimized);
    writer
        .join()
        .expect("joins")
        .expect("a change shorter than its transition time fails nothing, past the timeout too");

    f.set_access(1, 1, Change);
    let start = Instant::now();
    match v.write(0, &pattern(41, PIECE)) {
        Err(PoolError::Unavailable(_)) => {}
        other => panic!("expected the volume to be lost, got {other:?}"),
    }
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(2500) && took < Duration::from_secs(7),
        "failed after {took:?}, not at the one second timeout but near the three second transition time"
    );

    f.set_access(0, 1, Optimized);
    assert!(until(SEEN, || v.write(0, &pattern(42, PIECE)).is_ok()));
}

#[test]
fn a_path_without_the_volume_is_kept_and_used_once_the_volume_is_attached_there() {
    let f = fake(ana(5), 2);
    f.attach(1, 1, false);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 5, 0, 32);
    assert_eq!((f.taken(1, 1), f.refused(1, 1)), (0, 0));
    f.attach(1, 1, true);
    f.set_access(0, 1, Inaccessible);
    let n = Cell::new(32);
    assert!(until(SEEN, || {
        write_pieces(&v, 5, n.get(), 4);
        n.set(n.get() + 4);
        f.taken(1, 1) > 0
    }));
}

#[test]
fn two_namespaces_on_one_target_are_each_served_by_their_own_paths() {
    let f = fake(
        Options {
            ana: Some(5),
            second: true,
            ..Options::default()
        },
        2,
    );
    f.set_access(1, 1, Inaccessible);
    f.set_access(0, 2, Inaccessible);
    let one = connect_to(&f, NGUID);
    let two = connect_to(&f, NGUID_2);
    write_pieces(&one, 6, 0, 32);
    write_pieces(&two, 7, 0, 32);
    one.flush().expect("flushes");
    two.flush().expect("flushes");
    assert!(f.disk_of(1, 0, PIECE) == pattern(6, PIECE));
    assert!(f.disk_of(2, 0, PIECE) == pattern(7, PIECE));
    assert!(f.taken(0, 1) > 0 && f.taken(1, 2) > 0);
    assert_eq!(
        (
            f.taken(1, 1),
            f.refused(1, 1),
            f.taken(0, 2),
            f.refused(0, 2)
        ),
        (0, 0, 0, 0)
    );

    f.set_access(1, 1, Optimized);
    f.set_access(0, 1, Inaccessible);
    f.set_access(0, 2, Optimized);
    f.set_access(1, 2, Inaccessible);
    let n = Cell::new(32);
    assert!(until(SEEN, || {
        write_pieces(&one, 6, n.get(), 2);
        write_pieces(&two, 7, n.get(), 2);
        n.set(n.get() + 2);
        f.taken(1, 1) > 0 && f.taken(0, 2) > 0
    }));
    reads_back(&one, 6, n.get());
    reads_back(&two, 7, n.get());
}

#[test]
fn connect_waits_for_a_path_to_serve_for_the_transition_time() {
    let f = fake(ana(6), 2);
    f.set_access(0, 1, Inaccessible);
    f.set_access(1, 1, Change);
    let state = f.state.clone();
    let paths = f.paths.clone();
    let later = {
        let f = Fake {
            state,
            paths: paths.clone(),
        };
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(1));
            f.set_access(1, 1, Optimized);
        })
    };
    let start = Instant::now();
    let v = connect(&f, 2, Duration::from_secs(1));
    later.join().expect("joins");
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(v.size(), 16 << 20);
    v.write(0, &pattern(8, PIECE)).expect("writes");

    let never = fake(ana(2), 2);
    never.set_access(0, 1, Inaccessible);
    never.set_access(1, 1, Change);
    let start = Instant::now();
    match PoolVolume::connect(&config(never.paths.clone(), 2, Duration::from_secs(1))) {
        Err(PoolError::Unreachable {
            fault: Fault::NotServed(Access::Ana(_)),
            ..
        }) => {}
        other => panic!("expected no serving path, got {other:?}"),
    }
    assert!(start.elapsed() >= Duration::from_secs(2));

    let nowhere = fake(ana(2), 2);
    nowhere.attach(0, 1, false);
    nowhere.attach(1, 1, false);
    assert!(matches!(
        PoolVolume::connect(&config(nowhere.paths.clone(), 2, Duration::from_secs(1))),
        Err(PoolError::NoNamespace(_))
    ));
}

#[test]
fn paths_that_take_different_largest_commands_leave_the_volume_with_the_smaller() {
    let f = fake(
        Options {
            ana: Some(5),
            mdts_of: vec![0, 2],
            ..Options::default()
        },
        2,
    );
    f.set_access(1, 1, Inaccessible);
    let v = connect(&f, 1, Duration::from_secs(2));
    assert_eq!(v.largest_command(), 16 << 10);
    let data = Arc::<[u8]>::from(pattern(9, 256 << 10));
    v.write(0, &data).expect("writes");
    assert_eq!(f.state.largest_seen.load(Ordering::SeqCst), 16 << 10);
}

#[test]
fn a_path_that_stops_serving_and_serves_again_between_two_reads_has_what_it_took_written_again() {
    {
        let f = fake(ana(5), 1);
        let v = connect(&f, 1, Duration::from_secs(2));
        v.write(0, &pattern(20, 4096)).expect("writes");
        v.flush().expect("flushes");
        v.write(0, &pattern(21, 4096)).expect("writes");
        let reads = f.state.log_reads.load(Ordering::SeqCst);
        f.set_access(0, 1, Inaccessible);
        f.set_access(0, 1, Optimized);
        assert!(until(SEEN, || f.state.log_reads.load(Ordering::SeqCst)
            >= reads + 2));
        thread::sleep(Duration::from_millis(200));
        assert!(
            matches!(v.flush(), Err(PoolError::Unflushed)),
            "the write the path took before it stopped serving is not safe"
        );
        v.write(0, &pattern(21, 4096)).expect("writes again");
        assert!(until(SEEN, || v.flush().is_ok()));
    }
}

#[test]
fn when_the_serving_node_is_lost_the_volume_waits_the_transition_time_for_another() {
    let f = fake(ana(5), 2);
    f.set_access(1, 1, Inaccessible);
    let v = connect(&f, 2, Duration::from_secs(1));
    write_pieces(&v, 22, 0, 4);
    f.set_path_down(0, true);
    f.set_access(1, 1, Change);
    let later = {
        let state = f.state.clone();
        let paths = f.paths.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(2));
            Fake { state, paths }.set_access(1, 1, Optimized);
        })
    };
    let start = Instant::now();
    v.write(0, &pattern(23, PIECE))
        .expect("the write waits for the other path, past the one second timeout");
    later.join().expect("joins");
    assert!(start.elapsed() >= Duration::from_secs(2));
    assert!(f.taken(1, 1) > 0);
}

#[test]
fn when_the_optimized_path_is_lost_the_non_optimized_one_serves_and_the_first_is_taken_again_later()
{
    let f = fake(ana(5), 2);
    f.set_access(1, 1, NonOptimized);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 24, 0, 8);
    assert_eq!(f.taken(1, 1), 0);
    f.set_path_down(0, true);
    let n = Cell::new(8);
    assert!(until(SEEN, || {
        write_pieces(&v, 24, n.get(), 2);
        n.set(n.get() + 2);
        f.taken(1, 1) > 0
    }));
    let start = Instant::now();
    write_pieces(&v, 24, n.get(), 8);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "the other path serves at once now"
    );
    f.set_path_down(0, false);
    let back = f.taken(0, 1);
    assert!(until(SEEN, || {
        write_pieces(&v, 24, n.get(), 2);
        f.taken(0, 1) > back
    }));
}

#[test]
fn a_namespace_detached_from_a_serving_path_fails_nothing_and_is_looked_for_again() {
    let f = fake(
        Options {
            ana: Some(5),
            second: true,
            ..Options::default()
        },
        2,
    );
    f.move_group(2, 1);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 25, 0, 16);
    assert!(f.taken(0, 1) > 0 && f.taken(1, 1) > 0);
    f.attach(0, 1, false);
    write_pieces(&v, 25, 16, 64);
    assert!(f.refused(0, 1) > 0, "the detach was met by commands");
    let refused = f.refused(0, 1);
    write_pieces(&v, 25, 80, 64);
    assert_eq!(
        f.refused(0, 1),
        refused,
        "once refused for the namespace, the path is not sent to, though its group stays in the log"
    );
    reads_back(&v, 25, 144);
}

#[test]
fn a_namespace_moved_to_another_group_is_followed() {
    let f = fake(
        Options {
            ana: Some(5),
            second: true,
            ..Options::default()
        },
        2,
    );
    f.move_group(2, 1);
    f.set_access(1, 1, Inaccessible);
    f.set_group_access(0, 7, Inaccessible);
    f.set_group_access(1, 7, Optimized);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 26, 0, 8);
    assert_eq!(f.taken(1, 1), 0);
    f.move_group(1, 7);
    let n = Cell::new(8);
    assert!(until(SEEN, || {
        write_pieces(&v, 26, n.get(), 2);
        n.set(n.get() + 2);
        f.taken(1, 1) > 0
    }));
    let before = (f.taken(0, 1), f.refused(0, 1));
    write_pieces(&v, 26, n.get(), 16);
    assert_eq!((f.taken(0, 1), f.refused(0, 1)), before);
}

#[test]
fn a_log_longer_than_one_command_is_read_whole() {
    let f = fake(
        Options {
            ana: Some(5),
            mdts: 1,
            extra_groups: 600,
            ..Options::default()
        },
        2,
    );
    f.move_group(1, 1000);
    f.set_access(1, 1, Inaccessible);
    let v = connect(&f, 2, Duration::from_secs(2));
    let reads = f.state.log_reads.load(Ordering::SeqCst);
    write_pieces(&v, 27, 0, 8);
    assert!(f.taken(0, 1) > 0);
    assert_eq!((f.taken(1, 1), f.refused(1, 1)), (0, 0));
    assert!(reads >= 4, "the log was read in several commands");
    assert_eq!(
        f.state.log_past_end.load(Ordering::SeqCst),
        0,
        "no read of the log started past its end"
    );
}

#[test]
fn a_log_the_target_refuses_to_give_keeps_the_path_and_its_controller() {
    let f = fake(ana(5), 1);
    let v = connect(&f, 1, Duration::from_secs(2));
    write_pieces(&v, 28, 0, 4);
    v.flush().expect("flushes");
    let admins = f.state.admins.load(Ordering::SeqCst);
    f.state.refuse_log.store(true, Ordering::SeqCst);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(6) {
        write_pieces(&v, 28, 0, 4);
        v.flush()
            .expect("flushes: the controller and its session are kept");
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        f.state.admins.load(Ordering::SeqCst),
        admins,
        "no controller was set up again"
    );
    f.state.refuse_log.store(false, Ordering::SeqCst);
}

#[test]
fn another_group_changing_never_keeps_this_volume_from_flushing_whatever_counts_the_target_keeps() {
    for (no_group_counts, shared_counts) in [(false, false), (true, false), (false, true)] {
        let f = fake(
            Options {
                ana: Some(5),
                second: true,
                no_group_counts,
                shared_counts,
                ..Options::default()
            },
            1,
        );
        let v = connect(&f, 1, Duration::from_secs(2));
        write_pieces(&v, 30, 0, 4);
        v.flush().expect("flushes");
        let admins = f.state.admins.load(Ordering::SeqCst);
        let toggling = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let toggler = {
            let (state, paths, toggling) = (f.state.clone(), f.paths.clone(), toggling.clone());
            thread::spawn(move || {
                let f = Fake { state, paths };
                let mut inaccessible = false;
                while toggling.load(Ordering::SeqCst) {
                    inaccessible = !inaccessible;
                    let state = if inaccessible {
                        Inaccessible
                    } else {
                        Optimized
                    };
                    f.set_access(0, 2, state);
                    thread::sleep(Duration::from_millis(300));
                }
            })
        };
        let start = Instant::now();
        let mut flushes = 0;
        while start.elapsed() < Duration::from_secs(4) {
            write_pieces(&v, 30, 0, 4);
            v.flush().unwrap_or_else(|e| {
                panic!("flush {flushes} (no counts {no_group_counts}, shared {shared_counts}): {e}")
            });
            flushes += 1;
            thread::sleep(Duration::from_millis(200));
        }
        toggling.store(false, Ordering::SeqCst);
        toggler.join().expect("joins");
        assert_eq!(
            f.state.admins.load(Ordering::SeqCst),
            admins,
            "no controller set up again (no counts {no_group_counts}, shared {shared_counts})"
        );
    }
}

#[test]
fn one_controller_lost_on_a_path_that_answers_starts_again_alone() {
    let f = fake(ana(5), 2);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 31, 0, 8);
    v.flush().expect("flushes");
    let admins = f.state.admins.load(Ordering::SeqCst);
    f.kill_one_admin();
    assert!(until(SEEN, || f.state.admins.load(Ordering::SeqCst) > admins));
    thread::sleep(Duration::from_secs(3));
    write_pieces(&v, 31, 0, 8);
    assert_eq!(
        f.state.admins.load(Ordering::SeqCst),
        admins + 1,
        "only the lost controller is set up again"
    );
}

#[test]
fn a_volume_moving_often_between_paths_follows_each_move_at_once() {
    let f = fake(ana(30), 2);
    f.set_access(1, 1, Inaccessible);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 32, 0, 4);
    let writing = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let writer = {
        let (v, writing) = (v.clone(), writing.clone());
        thread::spawn(move || {
            let mut last = Instant::now();
            let mut longest = Duration::ZERO;
            let mut n = 0u64;
            while writing.load(Ordering::SeqCst) {
                v.write((n % 64) * PIECE as u64, &pattern(33 + n, PIECE))
                    .expect("no write fails for a move");
                longest = longest.max(last.elapsed());
                last = Instant::now();
                n += 1;
            }
            longest
        })
    };
    for round in 0..6 {
        thread::sleep(Duration::from_millis(1200));
        let (to, from) = if round % 2 == 0 { (1, 0) } else { (0, 1) };
        f.set_access(to, 1, Optimized);
        f.set_access(from, 1, Inaccessible);
    }
    thread::sleep(Duration::from_millis(600));
    writing.store(false, Ordering::SeqCst);
    let longest = writer.join().expect("joins");
    assert!(
        longest < Duration::from_millis(1500),
        "the longest pause between two writes was {longest:?}: a controller leaving a path follows at once"
    );
}

#[test]
fn when_no_path_answers_work_fails_after_the_timeout_not_the_transition_time() {
    let f = fake(ana(8), 2);
    let v = connect(&f, 2, Duration::from_secs(1));
    write_pieces(&v, 34, 0, 4);
    f.set_path_down(0, true);
    f.set_path_down(1, true);
    let start = Instant::now();
    match v.write(0, &pattern(35, PIECE)) {
        Err(PoolError::Unavailable(_) | PoolError::Lost(_)) => {}
        other => panic!("expected the write to fail, got {other:?}"),
    }
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "failed after {:?}: nothing says a change is under way",
        start.elapsed()
    );
}

#[test]
fn background_work_sent_again_after_a_refusal_never_goes_ahead_of_waited_work() {
    let f = fake(ana(10), 1);
    let v = connect(&f, 1, Duration::from_secs(5));
    write_pieces(&v, 36, 0, 1);
    f.set_access(0, 1, Change);
    let (tx, rx) = std::sync::mpsc::channel();
    for i in 0..8u64 {
        let tx = tx.clone();
        crate::in_background(|| {
            v.write_then(i * 4096, Arc::from(pattern(37 + i, 4096)), move |r| {
                let _ = tx.send(r);
            });
        });
    }
    assert!(
        until(SEEN, || f.refused(0, 1) >= 1),
        "a background write was refused"
    );
    thread::sleep(Duration::from_millis(200));
    for i in 0..8u64 {
        let tx = tx.clone();
        v.write_then(
            (64 + i) * 4096,
            Arc::from(pattern(47 + i, 4096)),
            move |r| {
                let _ = tx.send(r);
            },
        );
    }
    thread::sleep(Duration::from_millis(300));
    let taken = lock(&f.state.order).len();
    f.set_access(0, 1, Optimized);
    for _ in 0..16 {
        rx.recv_timeout(SEEN)
            .expect("every write finishes")
            .expect("every write succeeds");
    }
    let order: Vec<u64> = lock(&f.state.order)[taken..].iter().map(|o| o.2).collect();
    let first_background = order
        .iter()
        .position(|&lba| lba < 64 * 8)
        .expect("the background writes were taken");
    assert!(
        first_background >= 4,
        "background work sent again went ahead of waited work: {order:?}"
    );
}

#[test]
fn a_log_that_grows_between_its_header_and_its_groups_is_read_again_whole() {
    let f = fake(
        Options {
            ana: Some(5),
            extra_groups: 2,
            ..Options::default()
        },
        1,
    );
    f.move_group(1, 1000);
    f.state.grow.store(3, Ordering::SeqCst);
    let v = connect(&f, 1, Duration::from_secs(2));
    write_pieces(&v, 38, 0, 4);
    assert_eq!(f.state.grow.load(Ordering::SeqCst), 0, "the log grew");
    v.flush().expect("flushes");
}

#[test]
fn a_second_group_appearing_on_a_shared_count_target_never_keeps_this_volume_from_flushing() {
    let f = fake(
        Options {
            ana: Some(5),
            second: true,
            shared_counts: true,
            ..Options::default()
        },
        1,
    );
    f.attach(0, 2, false);
    let v = connect(&f, 1, Duration::from_secs(2));
    write_pieces(&v, 40, 0, 4);
    v.flush().expect("flushes");
    let reads = f.state.log_reads.load(Ordering::SeqCst);
    f.set_access(0, 1, Optimized);
    assert!(until(SEEN, || f.state.log_reads.load(Ordering::SeqCst)
        >= reads + 2));
    assert!(
        until(SEEN, || {
            write_pieces(&v, 40, 0, 4);
            v.flush().is_ok()
        }),
        "while its group is alone in the log, a moved count tells of this volume, once"
    );
    f.attach(0, 2, true);
    let admins = f.state.admins.load(Ordering::SeqCst);
    let start = Instant::now();
    let mut inaccessible = false;
    while start.elapsed() < Duration::from_secs(4) {
        inaccessible = !inaccessible;
        f.set_access(
            0,
            2,
            if inaccessible {
                Inaccessible
            } else {
                Optimized
            },
        );
        write_pieces(&v, 40, 0, 4);
        v.flush()
            .expect("another group's changes never end this volume's sessions");
        thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(f.state.admins.load(Ordering::SeqCst), admins);
}

#[test]
fn a_brief_outage_of_the_only_serving_path_is_over_soon_after_the_path_is_back() {
    let f = fake(ana(5), 1);
    let v = connect(&f, 1, Duration::from_secs(2));
    write_pieces(&v, 41, 0, 4);
    let start = Instant::now();
    f.set_path_down(0, true);
    let writer = {
        let v = v.clone();
        thread::spawn(move || v.write(0, &pattern(42, PIECE)))
    };
    thread::sleep(Duration::from_millis(300));
    f.set_path_down(0, false);
    writer
        .join()
        .expect("joins")
        .expect("the write waits out the outage");
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "the write took {:?} for a 300 ms outage",
        start.elapsed()
    );
}

#[test]
fn a_controller_set_up_again_while_the_target_refuses_its_log_keeps_the_path_as_known() {
    let f = fake(ana(5), 1);
    let v = connect(&f, 1, Duration::from_secs(2));
    write_pieces(&v, 43, 0, 4);
    v.flush().expect("flushes");
    f.state.refuse_log.store(true, Ordering::SeqCst);
    let admins = f.state.admins.load(Ordering::SeqCst);
    f.set_path_down(0, true);
    f.set_path_down(0, false);
    assert!(until(SEEN, || f.state.admins.load(Ordering::SeqCst) > admins));
    let start = Instant::now();
    write_pieces(&v, 43, 0, 4);
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "the controller set up again serves at once: {:?}",
        start.elapsed()
    );
    v.flush().expect("flushes");
    f.state.refuse_log.store(false, Ordering::SeqCst);
}

#[test]
fn a_standby_path_watched_again_while_the_target_refuses_its_log_takes_over_as_known() {
    let f = fake(ana(5), 2);
    f.set_access(1, 1, NonOptimized);
    let v = connect(&f, 1, Duration::from_secs(2));
    write_pieces(&v, 44, 0, 4);
    assert_eq!(f.taken(1, 1), 0);
    f.state.refuse_log.store(true, Ordering::SeqCst);
    let admins = f.state.admins.load(Ordering::SeqCst);
    f.set_path_down(1, true);
    f.set_path_down(1, false);
    assert!(
        until(SEEN, || f.state.admins.load(Ordering::SeqCst) > admins),
        "the standby is watched again"
    );
    f.set_path_down(0, true);
    let n = Cell::new(4);
    assert!(
        until(SEEN, || {
            let ok = v
                .write(n.get() * PIECE as u64, &pattern(44 + n.get(), PIECE))
                .is_ok();
            n.set(n.get() + 1);
            ok && f.taken(1, 1) > 0
        }),
        "the standby, kept as non-optimized, serves once the optimized path is lost"
    );
    f.state.refuse_log.store(false, Ordering::SeqCst);
}

/// A target that says in the log's header how many descriptors its answer
/// holds rather than how many the log has (LightOS) has its log read: a read
/// of the header alone would say none.
#[test]
fn a_target_counting_the_descriptors_of_its_answer_has_its_log_read() {
    let f = fake(
        Options {
            ana: Some(5),
            counts_answer: true,
            ..Options::default()
        },
        2,
    );
    f.move_group(1, 1000);
    f.set_access(1, 1, Inaccessible);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 41, 0, 8);
    assert!(f.taken(0, 1) > 0, "the path its group serves on takes work");
    assert_eq!(
        (f.taken(1, 1), f.refused(1, 1)),
        (0, 0),
        "the path its group is inaccessible on takes none"
    );
    reads_back(&v, 41, 8);
}

/// The same with a log longer than one command and than the header's read
/// holds: its header counts only the first command's descriptors, and every
/// group is still read, the volume's last.
#[test]
fn a_long_log_from_a_target_counting_the_descriptors_of_its_answer_is_read_whole() {
    let f = fake(
        Options {
            ana: Some(5),
            mdts: 1,
            extra_groups: 600,
            counts_answer: true,
            ..Options::default()
        },
        2,
    );
    f.move_group(1, 1000);
    f.set_access(1, 1, Inaccessible);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 42, 0, 8);
    assert!(f.taken(0, 1) > 0, "the path its group serves on takes work");
    assert_eq!((f.taken(1, 1), f.refused(1, 1)), (0, 0));
}

/// A log a target counting its answer gives of a thousand groups, read in
/// commands of 8 KiB, is read whole, and no command starts past its end:
/// a controller refuses that, and the log would not be read at all.
#[test]
fn a_log_read_asking_for_more_than_it_holds_sends_no_command_past_its_end() {
    let f = fake(
        Options {
            ana: Some(5),
            mdts: 1,
            extra_groups: 1000,
            counts_answer: true,
            ..Options::default()
        },
        2,
    );
    f.move_group(1, 2000);
    f.set_access(1, 1, Inaccessible);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 43, 0, 8);
    assert!(f.taken(0, 1) > 0, "the path its group serves on takes work");
    assert_eq!((f.taken(1, 1), f.refused(1, 1)), (0, 0));
    assert_eq!(
        f.state.log_past_end.load(Ordering::SeqCst),
        0,
        "no read of the log started past its end"
    );
}

/// A log that grows between its header and its groups, from a target that
/// counts the descriptors of its answer, is read whole: the volume's group,
/// last, is found.
#[test]
fn a_log_that_grows_while_read_from_a_target_counting_its_answer_is_read_whole() {
    let f = fake(
        Options {
            ana: Some(5),
            extra_groups: 2,
            counts_answer: true,
            ..Options::default()
        },
        2,
    );
    f.move_group(1, 1000);
    f.set_access(1, 1, Inaccessible);
    f.state.grow.store(3, Ordering::SeqCst);
    let v = connect(&f, 2, Duration::from_secs(2));
    write_pieces(&v, 44, 0, 8);
    assert_eq!(f.state.grow.load(Ordering::SeqCst), 0, "the log grew");
    assert!(f.taken(0, 1) > 0, "the path its group serves on takes work");
    assert_eq!((f.taken(1, 1), f.refused(1, 1)), (0, 0));
}
