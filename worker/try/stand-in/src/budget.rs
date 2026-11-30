use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::bail;

pub const BYTES: u64 = 16 << 30;
pub const TIME: Duration = Duration::from_secs(30 * 60);

pub enum Limit {
    Kept,
    Over,
}

pub struct Budget {
    limit: Limit,
    began: Instant,
    spent: Mutex<u64>,
}

impl Budget {
    pub fn new(limit: Limit) -> Self {
        Self {
            limit,
            began: Instant::now(),
            spent: Mutex::new(0),
        }
    }

    pub fn spend(&self, bytes: u64, what: &str) -> anyhow::Result<()> {
        let mut spent = self.spent.lock().expect("the budget is not poisoned");
        let after = spent.saturating_add(bytes);
        if let Limit::Kept = self.limit {
            if after > BYTES {
                bail!(
                    "{what} would take this run's pool traffic to {} MiB, past its limit of {} MiB; start the stand-in with --over-the-limit to pass it",
                    after >> 20,
                    BYTES >> 20
                );
            }
            if self.began.elapsed() > TIME {
                bail!(
                    "this run has moved data to and from the pool for more than {TIME:?}, its limit; start the stand-in with --over-the-limit to pass it"
                );
            }
        }
        *spent = after;
        tracing::info!(what, bytes, spent = after, "pool traffic counted");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_stops_at_its_limit_unless_told_to_go_over() {
        let kept = Budget::new(Limit::Kept);
        assert!(kept.spend(BYTES - 1, "most").is_ok());
        assert!(kept.spend(2, "more").is_err());
        assert!(kept.spend(1, "the last byte").is_ok());
        let over = Budget::new(Limit::Over);
        assert!(over.spend(BYTES * 4, "a lot").is_ok());
    }
}
