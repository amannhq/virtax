use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::time::Duration;

use tokio::time::Instant;

use ipnet::Ipv4Net;
use virtax_fabric_maps::MOST_WAYS;

use crate::rib::{Hops, Reaching, Wanted};
use crate::session::RESTART_TIME;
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
    /// Whether the map written to is no longer the one pinned, and another is now
    /// written to: what it holds must then be read again and written whole.
    ///
    /// # Errors
    ///
    /// When the pinned map cannot be opened, made, or written by this build.
    fn renewed(&mut self) -> io::Result<bool>;
}

const SAY_AGAIN: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Table,
    Map,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Table => "the kernel's table",
            Self::Map => "the learned map",
        })
    }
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
    pub fn new(found_from_before: bool, now: Instant) -> Self {
        if found_from_before {
            Self::Restarting {
                until: now + Duration::from_secs(u64::from(RESTART_TIME)),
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
    pub crowded: usize,
}

pub struct Reconciler<T, L> {
    table: T,
    learned: L,
    holds: Wanted,
    said: BTreeSet<(Place, String)>,
    map_said_at: Option<Instant>,
    map_said: u32,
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
            said: BTreeSet::new(),
            map_said_at: None,
            map_said: 0,
        })
    }

    fn fault(&mut self, place: Place, error: &io::Error) {
        if self.said.insert((place, error.to_string())) {
            tracing::warn!(%place, %error, "a route was refused: said once for each cause, while it lasts");
        }
    }

    fn settled(&mut self, failed: BTreeSet<Place>) {
        self.said.retain(|(place, _)| failed.contains(place));
    }

    /// Opens the learned map again when its pin is gone or holds another map, and
    /// then reads what it holds, so that everything is written to it again.
    pub fn renew(&mut self) {
        match self.learned.renewed() {
            Ok(false) => {}
            Ok(true) => match self.learned.read() {
                Ok(learned) => self.holds.learned = learned,
                Err(error) => {
                    self.holds.learned.clear();
                    self.fault(Place::Map, &error);
                }
            },
            Err(error) => {
                let now = Instant::now();
                let again = self.map_said_at.is_none_or(|said| now >= said + SAY_AGAIN);
                if again {
                    self.map_said_at = Some(now);
                    self.map_said += 1;
                    tracing::error!(%error, "the learned map cannot be written: packets into the fabric go nowhere until it can");
                }
                return;
            }
        }
        self.map_said_at = None;
    }

    /// Reads the kernel's table and the map again, for what was lost behind the
    /// reconciler's back: the kernel deletes a route when every next hop's device
    /// goes down.
    ///
    /// # Errors
    ///
    /// When either cannot be read; what was held is then kept.
    pub fn refresh(&mut self) -> io::Result<()> {
        let endpoints = self.table.read()?;
        let learned = self.learned.read()?;
        self.holds = Wanted { endpoints, learned };
        Ok(())
    }

    #[must_use]
    pub fn found_from_before(&self) -> bool {
        !self.holds.endpoints.is_empty() || !self.holds.learned.is_empty()
    }

    #[must_use]
    pub const fn holds(&self) -> &Wanted {
        &self.holds
    }

    /// Makes the host hold what is wanted. While removing is held, a route already
    /// held stays as it is, less the ways over links that no longer carry; only
    /// what is missing is added.
    pub fn apply(
        &mut self,
        wanted: &Wanted,
        removing: Removing,
        carrying: &BTreeSet<u32>,
    ) -> Applied {
        let mut applied = Applied::default();
        let mut failed = BTreeSet::new();
        let held = removing == Removing::Held;
        for (block, hops) in &wanted.endpoints {
            let kept: Option<Hops> = self.holds.endpoints.get(block).map(|kept| {
                kept.iter()
                    .filter(|(index, _)| carrying.contains(index))
                    .copied()
                    .collect()
            });
            let hops = match kept {
                Some(kept) if held && !kept.is_empty() => kept,
                _ => hops.clone(),
            };
            if self.holds.endpoints.get(block) == Some(&hops) {
                continue;
            }
            match self.table.put(*block, &hops) {
                Ok(()) => {
                    self.holds.endpoints.insert(*block, hops);
                    applied.put += 1;
                }
                Err(error) => {
                    self.fault(Place::Table, &error);
                    failed.insert(Place::Table);
                    applied.failed += 1;
                }
            }
        }
        if held {
            let narrowed: Vec<(Ipv4Net, Hops)> = self
                .holds
                .endpoints
                .iter()
                .filter(|(block, _)| !wanted.endpoints.contains_key(block))
                .filter_map(|(block, hops)| {
                    let carried: Hops = hops
                        .iter()
                        .filter(|(index, _)| carrying.contains(index))
                        .copied()
                        .collect();
                    (!carried.is_empty() && carried != *hops).then_some((*block, carried))
                })
                .collect();
            for (block, hops) in narrowed {
                match self.table.put(block, &hops) {
                    Ok(()) => {
                        self.holds.endpoints.insert(block, hops);
                        applied.put += 1;
                    }
                    Err(error) => {
                        self.fault(Place::Table, &error);
                        failed.insert(Place::Table);
                        applied.failed += 1;
                    }
                }
            }
        }
        for (key, ways) in &wanted.learned {
            let mut ways = match self.holds.learned.get(key) {
                Some(kept) if held => kept.clone(),
                _ => ways.clone(),
            };
            if ways.len() > MOST_WAYS {
                ways = ways.into_iter().take(MOST_WAYS).collect();
            }
            if self.holds.learned.get(key) == Some(&ways) {
                continue;
            }
            if wanted
                .learned
                .get(key)
                .is_some_and(|all| all.len() > MOST_WAYS)
            {
                tracing::warn!(vni = %key.0, block = %key.1, most = MOST_WAYS, "a learned route is reached by more endpoints than its map holds: the first are kept");
                applied.crowded += 1;
            }
            match self.learned.put(*key, &ways) {
                Ok(()) => {
                    self.holds.learned.insert(*key, ways);
                    applied.put += 1;
                }
                Err(error) => {
                    self.fault(Place::Map, &error);
                    failed.insert(Place::Map);
                    applied.failed += 1;
                }
            }
        }
        if removing == Removing::Held {
            self.settled(failed);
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
                    self.fault(Place::Table, &error);
                    failed.insert(Place::Table);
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
                    self.fault(Place::Map, &error);
                    failed.insert(Place::Map);
                    applied.failed += 1;
                }
            }
        }
        self.settled(failed);
        applied
    }
}

#[cfg(test)]
#[path = "reconcile_tests.rs"]
mod tests;
