use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const LEADER_LOST_AFTER: Duration = Duration::from_millis(crate::raft::ELECTION_TIMEOUT_MAX);

#[derive(Debug, Default)]
pub struct Heard(Mutex<Option<Instant>>);

impl Heard {
    pub fn now(&self) {
        if let Ok(mut last) = self.0.lock() {
            *last = Some(Instant::now());
        }
    }

    pub fn lately(&self) -> bool {
        self.0
            .lock()
            .ok()
            .and_then(|last| *last)
            .is_some_and(|last| last.elapsed() < LEADER_LOST_AFTER)
    }
}

pub fn effective(leader: Option<u64>, me: u64, heard: &Heard) -> Option<u64> {
    let leader = leader?;
    (leader == me || heard.lately()).then_some(leader)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leader_not_heard_from_for_an_election_timeout_is_no_leader() {
        let heard = Heard::default();
        assert_eq!(effective(Some(7), 1, &heard), None);
        assert_eq!(effective(Some(1), 1, &heard), Some(1));
        heard.now();
        assert_eq!(effective(Some(7), 1, &heard), Some(7));
        assert_eq!(effective(None, 1, &heard), None);
        if let Ok(mut last) = heard.0.lock() {
            *last = Instant::now().checked_sub(LEADER_LOST_AFTER);
        }
        assert_eq!(effective(Some(7), 1, &heard), None);
    }
}
