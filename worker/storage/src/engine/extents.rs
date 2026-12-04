use std::collections::BTreeMap;
use std::ops::Bound;

use super::format::Extent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Data(u64),
    Zero,
}

impl Place {
    fn advanced(self, sectors: u64) -> Place {
        match self {
            Place::Data(at) => Place::Data(at + sectors * 512),
            Place::Zero => Place::Zero,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    sectors: u64,
    place: Place,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece {
    Found {
        sector: u64,
        sectors: u64,
        place: Place,
    },
    Hole {
        sector: u64,
        sectors: u64,
    },
}

#[derive(Debug, Default, Clone)]
pub struct ExtentMap {
    runs: BTreeMap<u64, Run>,
    /// Every run with data, by where its data starts in the log and then by
    /// its first sector, with its length in sectors: so the runs whose data
    /// lies in one stretch of the log are found without walking the map.
    by_place: BTreeMap<(u64, u64), u64>,
    live: Live,
}

/// How many bytes of the map's data lie in each segment of the log: what a
/// segment still holds that a read can reach. Kept only once a segment size
/// is given.
#[derive(Debug, Default, Clone)]
struct Live {
    segment: u64,
    bytes: BTreeMap<u32, u64>,
}

impl Live {
    fn add(&mut self, place: Place, sectors: u64) {
        self.change(place, sectors, true);
    }

    fn remove(&mut self, place: Place, sectors: u64) {
        self.change(place, sectors, false);
    }

    fn change(&mut self, place: Place, sectors: u64, adding: bool) {
        let Place::Data(mut at) = place else {
            return;
        };
        if self.segment == 0 {
            return;
        }
        let mut left = sectors * 512;
        while left > 0 {
            let ordinal = u32::try_from(at / self.segment).unwrap_or(u32::MAX);
            let step = (self.segment - at % self.segment).min(left);
            let entry = self.bytes.entry(ordinal).or_insert(0);
            if adding {
                *entry += step;
            } else {
                *entry = entry.saturating_sub(step);
                if *entry == 0 {
                    self.bytes.remove(&ordinal);
                }
            }
            at += step;
            left -= step;
        }
    }
}

impl ExtentMap {
    /// The map of `extents`, each kept by its first sector; of two that start
    /// at one sector the later is kept. Built in bulk: a layer's or a
    /// checkpoint's extents come in the order of their sectors, and the tree
    /// is then made in one pass instead of one insert each.
    pub fn from_extents(extents: &[Extent]) -> Self {
        let runs: BTreeMap<u64, Run> = extents
            .iter()
            .map(|extent| {
                (
                    extent.sector,
                    Run {
                        sectors: extent.sectors,
                        place: extent.place.map_or(Place::Zero, Place::Data),
                    },
                )
            })
            .collect();
        let by_place = runs
            .iter()
            .filter_map(|(&start, run)| match run.place {
                Place::Data(at) => Some(((at, start), run.sectors)),
                Place::Zero => None,
            })
            .collect();
        Self {
            runs,
            by_place,
            live: Live::default(),
        }
    }

    /// The map of `extents` built one insert at a time: what the bulk build
    /// must match.
    #[cfg(test)]
    fn from_extents_one_by_one(extents: &[Extent]) -> Self {
        let mut map = Self::default();
        for extent in extents {
            map.put(
                extent.sector,
                Run {
                    sectors: extent.sectors,
                    place: extent.place.map_or(Place::Zero, Place::Data),
                },
            );
        }
        map
    }

    fn put(&mut self, start: u64, run: Run) {
        if let Some(old) = self.runs.insert(start, run)
            && let Place::Data(at) = old.place
        {
            self.by_place.remove(&(at, start));
        }
        if let Place::Data(at) = run.place {
            self.by_place.insert((at, start), run.sectors);
        }
    }

    fn take(&mut self, start: u64) -> Option<Run> {
        let run = self.runs.remove(&start)?;
        if let Place::Data(at) = run.place {
            self.by_place.remove(&(at, start));
        }
        Some(run)
    }

    /// The runs whose data starts at `from` or after it in the log and before
    /// `to`, found without walking the rest of the map.
    #[cfg(test)]
    pub fn extents_placed(&self, from: u64, to: u64) -> Vec<Extent> {
        let mut all = Vec::new();
        let mut cursor = (from, 0);
        loop {
            let (piece, next) = self.extents_placed_from(cursor, to, usize::MAX);
            all.extend(piece);
            match next {
                Some(next) => cursor = next,
                None => return all,
            }
        }
    }

    /// Up to `most` of the runs whose data lies from `cursor` on and before
    /// `to` in the log, and where to go on from: a lookup taken a piece at a
    /// time.
    pub fn extents_placed_from(
        &self,
        cursor: (u64, u64),
        to: u64,
        most: usize,
    ) -> (Vec<Extent>, Option<(u64, u64)>) {
        let mut out = Vec::new();
        for (&(at, start), &sectors) in self.by_place.range(cursor..(to, 0)) {
            if out.len() == most {
                return (out, Some((at, start)));
            }
            out.push(Extent {
                sector: start,
                sectors,
                place: Some(at),
            });
        }
        (out, None)
    }

    /// Up to `most` runs from `after` on, in the order of their sectors, and
    /// the sector to go on from: a copy of the map taken a piece at a time.
    pub fn extents_from(&self, after: u64, most: usize) -> (Vec<Extent>, Option<u64>) {
        let mut out = Vec::with_capacity(most.min(self.runs.len()));
        let mut next = None;
        for (&sector, run) in self.runs.range(after..) {
            if out.len() == most {
                next = Some(sector);
                break;
            }
            out.push(Extent {
                sector,
                sectors: run.sectors,
                place: match run.place {
                    Place::Data(at) => Some(at),
                    Place::Zero => None,
                },
            });
        }
        (out, next)
    }

    /// Counts from now on how many bytes of the map's data lie in each
    /// segment of `segment` bytes of the log.
    pub fn count_in(&mut self, segment: u64) {
        let mut live = Live {
            segment,
            bytes: BTreeMap::new(),
        };
        for run in self.runs.values() {
            live.add(run.place, run.sectors);
        }
        self.live = live;
    }

    /// The bytes of the map's data in each segment of the log that holds any.
    pub fn live(&self) -> &BTreeMap<u32, u64> {
        &self.live.bytes
    }

    pub fn extents(&self) -> Vec<Extent> {
        self.runs
            .iter()
            .map(|(&sector, run)| Extent {
                sector,
                sectors: run.sectors,
                place: match run.place {
                    Place::Data(at) => Some(at),
                    Place::Zero => None,
                },
            })
            .collect()
    }

    pub fn len(&self) -> usize {
        self.runs.len()
    }

    pub fn set(&mut self, sector: u64, sectors: u64, place: Place) {
        if sectors == 0 {
            return;
        }
        let end = sector + sectors;
        if let Some((&start, &run)) = self.runs.range(..sector).next_back()
            && start + run.sectors > sector
        {
            let covered = (start + run.sectors).min(end) - sector;
            self.live
                .remove(run.place.advanced(sector - start), covered);
            self.put(
                start,
                Run {
                    sectors: sector - start,
                    place: run.place,
                },
            );
            if start + run.sectors > end {
                self.put(
                    end,
                    Run {
                        sectors: start + run.sectors - end,
                        place: run.place.advanced(end - start),
                    },
                );
            }
        }
        let inside: Vec<u64> = self
            .runs
            .range(sector..end)
            .map(|(&start, _)| start)
            .collect();
        for start in inside {
            let Some(run) = self.take(start) else {
                continue;
            };
            self.live
                .remove(run.place, (start + run.sectors).min(end) - start);
            if start + run.sectors > end {
                self.put(
                    end,
                    Run {
                        sectors: start + run.sectors - end,
                        place: run.place.advanced(end - start),
                    },
                );
            }
        }
        self.live.add(place, sectors);
        if let Some((&before, run)) = self.runs.range_mut(..sector).next_back()
            && before + run.sectors == sector
            && joins(run.place, before, sector, place)
        {
            run.sectors += sectors;
            if let Place::Data(at) = run.place {
                self.by_place.insert((at, before), run.sectors);
            }
            return;
        }
        self.put(sector, Run { sectors, place });
    }

    pub fn pieces(&self, sector: u64, sectors: u64, out: &mut Vec<Piece>) {
        let end = sector + sectors;
        let mut at = sector;
        let first = self
            .runs
            .range(..=sector)
            .next_back()
            .filter(|(start, run)| *start + run.sectors > sector)
            .map(|(&start, _)| start)
            .unwrap_or(sector);
        for (&start, run) in self
            .runs
            .range((Bound::Included(first), Bound::Excluded(end)))
        {
            let run_end = start + run.sectors;
            if run_end <= at {
                continue;
            }
            if start > at {
                out.push(Piece::Hole {
                    sector: at,
                    sectors: start - at,
                });
                at = start;
            }
            let until = run_end.min(end);
            out.push(Piece::Found {
                sector: at,
                sectors: until - at,
                place: run.place.advanced(at - start),
            });
            at = until;
        }
        if at < end {
            out.push(Piece::Hole {
                sector: at,
                sectors: end - at,
            });
        }
    }
}

fn joins(before: Place, start: u64, sector: u64, place: Place) -> bool {
    match (before, place) {
        (Place::Zero, Place::Zero) => true,
        (Place::Data(at), Place::Data(next)) => at + (sector - start) * 512 == next,
        _ => false,
    }
}

#[cfg(test)]
#[path = "extents_placed_tests.rs"]
mod placed_tests;

#[cfg(test)]
#[path = "extents_bulk_tests.rs"]
mod bulk_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn model(map: &ExtentMap, sectors: u64) -> Vec<Option<Place>> {
        let mut out = Vec::new();
        map.pieces(0, sectors, &mut out);
        let mut flat = Vec::new();
        for piece in out {
            match piece {
                Piece::Found { sectors, place, .. } => {
                    (0..sectors).for_each(|i| flat.push(Some(place.advanced(i))))
                }
                Piece::Hole { sectors, .. } => (0..sectors).for_each(|_| flat.push(None)),
            }
        }
        flat
    }

    #[test]
    fn setting_overlapping_runs_matches_a_sector_by_sector_model() {
        let mut map = ExtentMap::default();
        let mut expected: Vec<Option<Place>> = vec![None; 300];
        let mut seed = 7u64;
        for round in 0..2000u64 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let sector = (seed >> 33) % 280;
            let sectors = 1 + (seed >> 20) % 20;
            let place = if round % 5 == 0 {
                Place::Zero
            } else {
                Place::Data(round << 20)
            };
            map.set(sector, sectors, place);
            for i in 0..sectors {
                expected[(sector + i) as usize] = Some(place.advanced(i));
            }
            assert_eq!(model(&map, 300), expected, "after round {round}");
        }
        let again = ExtentMap::from_extents(&map.extents());
        assert_eq!(model(&again, 300), expected);
    }

    fn recounted(map: &ExtentMap, segment: u64) -> BTreeMap<u32, u64> {
        let mut again = ExtentMap::from_extents(&map.extents());
        again.count_in(segment);
        again.live.bytes
    }

    #[test]
    fn the_live_bytes_of_each_segment_follow_every_overwrite() {
        let segment = 64 * 512;
        let mut map = ExtentMap::default();
        map.count_in(segment);
        let mut seed = 11u64;
        let mut log = 512u64;
        for round in 0..5000u64 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let sector = (seed >> 33) % 900;
            let sectors = 1 + (seed >> 20) % 40;
            let place = if round % 7 == 0 {
                Place::Zero
            } else {
                if log % segment + sectors * 512 > segment {
                    log = (log / segment + 1) * segment + 512;
                }
                let at = log;
                log += sectors * 512;
                Place::Data(at)
            };
            map.set(sector, sectors, place);
            assert_eq!(
                map.live.bytes,
                recounted(&map, segment),
                "after round {round}"
            );
        }
        let total: u64 = map.live().values().sum();
        let mapped: u64 = map
            .extents()
            .iter()
            .filter(|extent| extent.place.is_some())
            .map(|extent| extent.sectors * 512)
            .sum();
        assert_eq!(total, mapped);
        assert!(map.live().len() > 10, "{:?}", map.live());
    }

    #[test]
    fn adjacent_writes_join_into_one_run() {
        let mut map = ExtentMap::default();
        map.set(0, 8, Place::Data(4096));
        map.set(8, 8, Place::Data(8192));
        map.set(16, 8, Place::Zero);
        map.set(24, 8, Place::Zero);
        assert_eq!(map.len(), 2);
        let mut out = Vec::new();
        map.pieces(4, 40, &mut out);
        assert_eq!(
            out,
            vec![
                Piece::Found {
                    sector: 4,
                    sectors: 12,
                    place: Place::Data(4096 + 2048)
                },
                Piece::Found {
                    sector: 16,
                    sectors: 16,
                    place: Place::Zero
                },
                Piece::Hole {
                    sector: 32,
                    sectors: 12
                },
            ]
        );
    }
}
