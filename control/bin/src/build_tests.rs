use std::time::{Duration, Instant, SystemTime};

use super::{Watch, Watched, looked};

const AFTER: Duration = Duration::from_secs(3600);

struct Leader {
    watched: Option<Watched>,
    began: Instant,
    wall: SystemTime,
    raised: bool,
}

impl Leader {
    fn new() -> Self {
        Self {
            watched: None,
            began: Instant::now(),
            wall: SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
            raised: false,
        }
    }

    /// One look, `at` seconds into the test.
    fn look(&mut self, at: u64, leading: bool, to: Option<u32>, after: Duration) -> bool {
        let (watched, now) = looked(
            self.watched,
            leading,
            to,
            self.began + Duration::from_secs(at),
            self.wall + Duration::from_secs(at),
            after,
        );
        self.watched = watched;
        self.raised |= now;
        now
    }
}

#[test]
fn rules_all_nodes_could_apply_for_less_than_the_time_are_not_raised() {
    let mut leader = Leader::new();
    for at in (0..3600).step_by(60) {
        assert!(
            !leader.look(at, true, Some(2), AFTER),
            "raised after {at} s"
        );
    }
    assert!(!leader.raised);
}

#[test]
fn rules_all_nodes_could_apply_for_the_whole_time_are_raised() {
    let mut leader = Leader::new();
    assert!(!leader.look(0, true, Some(2), AFTER));
    assert!(!leader.look(3599, true, Some(2), AFTER));
    assert!(leader.look(3600, true, Some(2), AFTER));
}

#[test]
fn a_node_that_says_it_applies_less_in_between_starts_the_time_again() {
    let mut leader = Leader::new();
    leader.look(0, true, Some(2), AFTER);
    leader.look(3000, true, None, AFTER);
    assert!(!leader.look(3001, true, Some(2), AFTER));
    assert!(
        !leader.look(3600, true, Some(2), AFTER),
        "the hour counts from when all could again"
    );
    assert!(leader.look(3001 + 3600, true, Some(2), AFTER));
}

#[test]
fn newer_rules_all_can_apply_start_the_time_again() {
    let mut leader = Leader::new();
    leader.look(0, true, Some(2), AFTER);
    assert!(!leader.look(3600, true, Some(3), AFTER));
    assert!(leader.look(7200, true, Some(3), AFTER));
}

#[test]
fn a_control_node_that_becomes_the_leader_starts_the_time_again() {
    let mut leader = Leader::new();
    leader.look(0, false, Some(2), AFTER);
    leader.look(3000, false, Some(2), AFTER);
    assert!(!leader.look(3001, true, Some(2), AFTER));
    assert!(
        !leader.look(3600, true, Some(2), AFTER),
        "it did not watch before it led"
    );
    assert!(leader.look(3001 + 3600, true, Some(2), AFTER));
}

#[test]
fn a_leader_that_stops_leading_for_a_while_starts_the_time_again() {
    let mut leader = Leader::new();
    leader.look(0, true, Some(2), AFTER);
    leader.look(1800, false, Some(2), AFTER);
    assert!(!leader.look(3600, true, Some(2), AFTER));
    assert!(leader.look(7200, true, Some(2), AFTER));
}

#[test]
fn with_no_time_given_to_wait_the_rules_are_raised_at_once() {
    let mut leader = Leader::new();
    assert!(leader.look(0, true, Some(2), Duration::ZERO));
}

#[test]
fn the_raise_is_due_while_watched_and_then_nothing() {
    let watch = Watch::default();
    let mut leader = Leader::new();
    leader.look(0, true, Some(2), AFTER);
    *watch.0.lock().unwrap() = leader.watched;
    assert_eq!(
        watch.due(2, AFTER),
        Some(leader.wall + AFTER),
        "due an hour after every node could"
    );
    assert_eq!(watch.due(3, AFTER), None, "nothing for other rules");
    leader.look(3600, true, None, AFTER);
    *watch.0.lock().unwrap() = leader.watched;
    assert_eq!(
        watch.due(2, AFTER),
        None,
        "once the rules are agreed, nothing is due"
    );
}
