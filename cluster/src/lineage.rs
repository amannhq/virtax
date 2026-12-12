//! Which copy of a state a reader is handed, and what the changes between
//! the copies handed before it touched: so that a reader that made something
//! of one copy makes the same of a later one from the rows those changes
//! touched, and from the whole state only when it cannot.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::state::{Since, Touched};

/// How many steps a lineage keeps: a reader that skipped more copies than
/// this makes its own anew.
const KEPT: usize = 64;

/// Which copy of a state one maker of copies handed: no two copies it hands
/// have the same, and none of another maker has it either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(u64);

static VERSIONS: AtomicU64 = AtomicU64::new(1);

impl Version {
    fn next() -> Self {
        Self(VERSIONS.fetch_add(1, Ordering::Relaxed))
    }
}

impl Default for Version {
    fn default() -> Self {
        Self::next()
    }
}

/// A copy's version and the steps that led to it from the copies before.
#[derive(Debug, Clone, Default)]
pub struct Lineage {
    pub version: Version,
    steps: Arc<[(Version, Since)]>,
}

impl Lineage {
    /// What the changes from the copy of `from` to this one touched; none
    /// when this lineage does not lead from it.
    pub fn since(&self, from: Version) -> Option<Since> {
        if from == self.version {
            return Some(Since::default());
        }
        let start = self.steps.iter().position(|(at, _)| *at == from)?;
        Some(
            self.steps[start..]
                .iter()
                .fold(Since::default(), |since, (_, step)| {
                    since.then(step.clone())
                }),
        )
    }

    /// A copy that leads from no other: a reader makes its own anew.
    pub fn alone() -> Self {
        Self::default()
    }
}

/// What a maker of copies keeps to hand each one its lineage.
#[derive(Debug, Default)]
pub struct Following {
    version: Version,
    steps: VecDeque<(Version, Since)>,
}

impl Following {
    /// The lineage of the copy handed last.
    pub fn lineage(&self) -> Lineage {
        Lineage {
            version: self.version,
            steps: self.steps.iter().cloned().collect(),
        }
    }

    /// The next copy, made from the last one by changes that touched
    /// `touched`, one change's each.
    pub fn step(&mut self, touched: Since) -> Lineage {
        let from = self.version;
        self.version = Version::next();
        self.steps.push_back((from, touched));
        while self.steps.len() > KEPT {
            self.steps.pop_front();
        }
        self.lineage()
    }

    /// The next copy, made from the last one by changes that touched
    /// `touched`.
    pub fn stepped(&mut self, touched: Vec<Touched>) -> Lineage {
        self.step(Since::of(touched.into_iter().map(Arc::new)))
    }

    /// The next copy, made whole: no reader follows it from one before.
    pub fn anew(&mut self) -> Lineage {
        self.version = Version::next();
        self.steps.clear();
        self.lineage()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lineage_leads_from_the_copies_it_kept_and_from_no_other() {
        let mut following = Following::default();
        let first = following.lineage();
        let second = following.stepped(Vec::new());
        let third = following.stepped(Vec::new());
        assert!(third.since(first.version).is_some());
        assert!(third.since(second.version).is_some());
        assert!(
            third
                .since(third.version)
                .is_some_and(|since| since.is_empty())
        );
        assert!(
            second.since(third.version).is_none(),
            "not from a later one"
        );
        let anew = following.anew();
        assert!(
            anew.since(third.version).is_none(),
            "nor across a copy made whole"
        );
        assert!(Lineage::alone().since(anew.version).is_none());
        for _ in 0..KEPT {
            following.stepped(Vec::new());
        }
        assert!(
            following.lineage().since(anew.version).is_none(),
            "nor past what it keeps"
        );
    }
}
