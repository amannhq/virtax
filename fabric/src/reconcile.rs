use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::time::Duration;

use tokio::time::Instant;

use ipnet::Ipv4Net;

use crate::rib::{Hops, Reaching, Wanted};
use crate::wire::Vni;

pub trait Table {
    /// # Errors
    ///
    /// When the kernel's table cannot be read.
    fn read(&mut self) -> io::Result<BTreeMap<Ipv4Net, Hops>>;
    /// # Errors
    ///
    /// When the kernel refuses the route.
    fn put(&mut self, block: Ipv4Net, hops: &Hops) -> io::Result<()>;
    /// # Errors
    ///
    /// When the kernel refuses to remove the route.
    fn take(&mut self, block: Ipv4Net) -> io::Result<()>;
}

pub trait Learned {
    /// # Errors
    ///
    /// When the map cannot be read.
    fn read(&mut self) -> io::Result<BTreeMap<(Vni, Ipv4Net), BTreeSet<Reaching>>>;
    /// # Errors
    ///
    /// When the map refuses the entry.
    fn put(&mut self, key: (Vni, Ipv4Net), ways: &BTreeSet<Reaching>) -> io::Result<()>;
    /// # Errors
    ///
    /// When the map refuses to remove the entry.
    fn take(&mut self, key: (Vni, Ipv4Net)) -> io::Result<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removing {
    Allowed,
    Held,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    Open,
    Restarting { until: Instant },
}

impl Gate {
    #[must_use]
    pub fn new(found_from_before: bool, now: Instant, patience: Duration) -> Self {
        if found_from_before {
            Self::Restarting {
                until: now + patience,
            }
        } else {
            Self::Open
        }
    }

    pub fn removing(&mut self, now: Instant, all_said: bool) -> Removing {
        if let Self::Restarting { until } = *self
            && (all_said || now >= until)
        {
            *self = Self::Open;
        }
        match self {
            Self::Open => Removing::Allowed,
            Self::Restarting { .. } => Removing::Held,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub put: usize,
    pub taken: usize,
    pub failed: usize,
}

pub struct Reconciler<T, L> {
    table: T,
    learned: L,
    holds: Wanted,
}

impl<T: Table, L: Learned> Reconciler<T, L> {
    /// # Errors
    ///
    /// When what the last run left cannot be read back.
    pub fn new(mut table: T, mut learned: L) -> io::Result<Self> {
        let holds = Wanted {
            endpoints: table.read()?,
            learned: learned.read()?,
        };
        Ok(Self {
            table,
            learned,
            holds,
        })
    }

    #[must_use]
    pub fn found_from_before(&self) -> bool {
        !self.holds.endpoints.is_empty() || !self.holds.learned.is_empty()
    }

    #[must_use]
    pub const fn holds(&self) -> &Wanted {
        &self.holds
    }

    pub fn apply(&mut self, wanted: &Wanted, removing: Removing) -> Applied {
        let mut applied = Applied::default();
        for (block, hops) in &wanted.endpoints {
            if self.holds.endpoints.get(block) == Some(hops) {
                continue;
            }
            match self.table.put(*block, hops) {
                Ok(()) => {
                    self.holds.endpoints.insert(*block, hops.clone());
                    applied.put += 1;
                }
                Err(error) => {
                    tracing::warn!(%block, %error, "a route to an endpoint was not put in the kernel's table");
                    applied.failed += 1;
                }
            }
        }
        for (key, ways) in &wanted.learned {
            if self.holds.learned.get(key) == Some(ways) {
                continue;
            }
            match self.learned.put(*key, ways) {
                Ok(()) => {
                    self.holds.learned.insert(*key, ways.clone());
                    applied.put += 1;
                }
                Err(error) => {
                    tracing::warn!(vni = %key.0, block = %key.1, %error, "a learned route was not put in its map");
                    applied.failed += 1;
                }
            }
        }
        if removing == Removing::Held {
            return applied;
        }
        let gone: Vec<Ipv4Net> = self
            .holds
            .endpoints
            .keys()
            .filter(|block| !wanted.endpoints.contains_key(block))
            .copied()
            .collect();
        for block in gone {
            match self.table.take(block) {
                Ok(()) => {
                    self.holds.endpoints.remove(&block);
                    applied.taken += 1;
                }
                Err(error) => {
                    tracing::warn!(%block, %error, "a route to an endpoint was not taken out of the kernel's table");
                    applied.failed += 1;
                }
            }
        }
        let gone: Vec<(Vni, Ipv4Net)> = self
            .holds
            .learned
            .keys()
            .filter(|key| !wanted.learned.contains_key(key))
            .copied()
            .collect();
        for key in gone {
            match self.learned.take(key) {
                Ok(()) => {
                    self.holds.learned.remove(&key);
                    applied.taken += 1;
                }
                Err(error) => {
                    tracing::warn!(vni = %key.0, block = %key.1, %error, "a learned route was not taken out of its map");
                    applied.failed += 1;
                }
            }
        }
        applied
    }
}

#[cfg(test)]
#[path = "reconcile_tests.rs"]
mod tests;
