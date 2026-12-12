//! The pool's places as runs, the form the fifth rules keep them in: each
//! row a run of places that lie side by side on one pool volume with one
//! use, keyed by its volume and where it starts, so that the bytes of a key
//! sort as the keys do. A place nobody has is in no row; how much of a
//! volume is free is worked out from the runs. A place given a use splits
//! the run it lay in and joins the runs beside it that have the same use,
//! so a write touches a few runs, never the volume.

use rpds::RedBlackTreeMapSync;

use crate::proto;
use crate::proto::segment::Use;

/// How far apart two places lie when they are side by side.
pub const PLACE: u64 = 64 << 20;

/// A run's key: its pool volume and where its first place lies.
pub type RunKey = (String, u64);

/// A run: how many places lie side by side from its key on, and their use,
/// held or sealed (never free).
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub length: u64,
    pub r#use: Use,
}

impl Run {
    /// Where the place after its last lies, from `start`.
    fn end(&self, start: u64) -> Option<u64> {
        self.length
            .checked_mul(PLACE)
            .and_then(|length| start.checked_add(length))
    }
}

/// What a write did to the runs, in the order it did it: the rows a keep
/// writes again.
#[derive(Debug, Clone, PartialEq)]
pub enum Wrote {
    Put(RunKey, Run),
    Gone(RunKey),
}

/// The pool's places as runs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Runs {
    rows: RedBlackTreeMapSync<RunKey, Run>,
}

/// Whether a use is a place nobody has.
fn is_free(r#use: Option<&Use>) -> bool {
    matches!(r#use, None | Some(Use::Free(_)))
}

impl Runs {
    /// Runs as a store kept them, each under its key.
    pub fn from_rows(rows: Vec<(RunKey, Run)>) -> Self {
        let mut held = RedBlackTreeMapSync::new_sync();
        for (key, run) in rows {
            held.insert_mut(key, run);
        }
        Self { rows: held }
    }

    /// The runs of `places`, each place by its volume and where it lies, the
    /// first given for a place counting, as the list's first listing does.
    pub fn of<'a>(places: impl IntoIterator<Item = &'a proto::Segment>) -> Self {
        let mut first: std::collections::BTreeMap<RunKey, Option<&Use>> =
            std::collections::BTreeMap::new();
        for place in places {
            first
                .entry((place.on.clone(), place.at))
                .or_insert(place.r#use.as_ref());
        }
        let mut gathered: Vec<(RunKey, Run)> = Vec::new();
        for ((on, at), r#use) in first {
            let Some(r#use) = r#use.filter(|r#use| !is_free(Some(r#use))) else {
                continue;
            };
            match gathered.last_mut() {
                Some(((last_on, start), run))
                    if *last_on == on && run.end(*start) == Some(at) && run.r#use == *r#use =>
                {
                    run.length += 1;
                }
                _ => gathered.push((
                    (on, at),
                    Run {
                        length: 1,
                        r#use: r#use.clone(),
                    },
                )),
            }
        }
        let mut rows = RedBlackTreeMapSync::new_sync();
        for (key, run) in gathered {
            rows.insert_mut(key, run);
        }
        Self { rows }
    }

    /// Every run, in key order.
    pub fn rows(&self) -> impl Iterator<Item = (&RunKey, &Run)> {
        self.rows.iter()
    }

    /// How many runs there are.
    pub fn len(&self) -> usize {
        self.rows.size()
    }

    /// Whether there is no run: every place is free.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The run the place at `at` of `on` lies in, with its key.
    pub fn run_of(&self, on: &str, at: u64) -> Option<(&RunKey, &Run)> {
        let from = (String::from(on), 0);
        let to = (String::from(on), at);
        let (key, run) = self.rows.range(from..=to).next_back()?;
        let inside =
            run.end(key.1).is_none_or(|end| at < end) && (at - key.1).is_multiple_of(PLACE);
        inside.then_some((key, run))
    }

    /// The use of the place at `at` of `on`; none when nobody has it.
    pub fn use_at(&self, on: &str, at: u64) -> Option<&Use> {
        self.run_of(on, at).map(|(_, run)| &run.r#use)
    }

    /// Every run of `on` that has a place from `from` up to `to`, in key
    /// order: the runs read, no other.
    pub fn within(&self, on: &str, from: u64, to: u64) -> impl Iterator<Item = (&RunKey, &Run)> {
        let start = self
            .rows
            .range((String::from(on), 0)..=(String::from(on), from))
            .next_back()
            .map_or(from, |((_, start), _)| *start);
        self.rows
            .range((String::from(on), start)..(String::from(on), to.max(start)))
    }

    /// How many places from `from` up to `to` of `on` somebody has.
    pub fn taken_in(&self, on: &str, from: u64, to: u64) -> u64 {
        let places_below = |start: u64, bound: u64| bound.saturating_sub(start).div_ceil(PLACE);
        self.within(on, from, to)
            .map(|((_, start), run)| {
                let first = places_below(*start, from);
                let end = places_below(*start, to).min(run.length);
                end.saturating_sub(first)
            })
            .sum()
    }

    /// The places as a list in key order, each run's places one by one.
    pub fn places(&self) -> impl Iterator<Item = proto::Segment> + '_ {
        self.rows.iter().flat_map(|((on, start), run)| {
            (0..run.length).map(move |n| proto::Segment {
                on: on.clone(),
                at: start + n * PLACE,
                r#use: Some(run.r#use.clone()),
            })
        })
    }

    /// The run before the key `(on, at)` in key order, on `on`.
    fn before(&self, on: &str, at: u64) -> Option<(RunKey, Run)> {
        self.rows
            .range((String::from(on), 0)..(String::from(on), at))
            .next_back()
            .map(|(key, run)| (key.clone(), run.clone()))
    }

    /// The run after the key `(on, at)` in key order, on `on`.
    fn after(&self, on: &str, at: u64) -> Option<(RunKey, Run)> {
        use std::ops::Bound::{Excluded, Unbounded};
        self.rows
            .range::<RunKey, _>((Excluded((String::from(on), at)), Unbounded))
            .next()
            .filter(|(key, _)| key.0 == on)
            .map(|(key, run)| (key.clone(), run.clone()))
    }

    fn put(&mut self, key: RunKey, run: Run, wrote: &mut Vec<Wrote>) {
        self.rows.insert_mut(key.clone(), run.clone());
        wrote.push(Wrote::Put(key, run));
    }

    fn gone(&mut self, key: RunKey, wrote: &mut Vec<Wrote>) {
        self.rows.remove_mut(&key);
        wrote.push(Wrote::Gone(key));
    }

    /// Gives the `count` places side by side from `from` of `on` the use
    /// `r#use` (free: no use), as [`Runs::set`] of each in turn would: the
    /// runs about the stretch read and written, not each place. Place by
    /// place when a run kept in the stretch does not lie on its places.
    pub fn set_range(&mut self, on: &str, from: u64, count: u64, r#use: Option<Use>) -> Vec<Wrote> {
        let Some(to) = count
            .checked_mul(PLACE)
            .and_then(|length| from.checked_add(length))
        else {
            return Vec::new();
        };
        let lies_on = |start: u64| start.abs_diff(from).is_multiple_of(PLACE);
        let mut overlapping: Vec<(RunKey, Run)> = self
            .rows
            .range((String::from(on), from)..(String::from(on), to))
            .map(|(key, run)| (key.clone(), run.clone()))
            .collect();
        if let Some((key, run)) = self.before(on, from)
            && run.end(key.1).is_none_or(|end| end > from)
        {
            overlapping.insert(0, (key, run));
        }
        if count < 2 || overlapping.iter().any(|((_, start), _)| !lies_on(*start)) {
            let mut wrote = Vec::new();
            for n in 0..count {
                wrote.extend(self.set(on, from + n * PLACE, r#use.clone()));
            }
            return settled(wrote);
        }
        let mut wrote = Vec::new();
        for (key, run) in overlapping {
            self.gone(key.clone(), &mut wrote);
            let end = run.end(key.1).unwrap_or(u64::MAX);
            if key.1 < from {
                self.put(
                    key.clone(),
                    Run {
                        length: (from - key.1) / PLACE,
                        r#use: run.r#use.clone(),
                    },
                    &mut wrote,
                );
            }
            if end > to {
                self.put(
                    (String::from(on), to),
                    Run {
                        length: (end - to) / PLACE,
                        r#use: run.r#use.clone(),
                    },
                    &mut wrote,
                );
            }
        }
        match r#use.filter(|r#use| !is_free(Some(r#use))) {
            None => {
                if let Some((before_key, before)) = self.before(on, from)
                    && let Some((after_key, after)) = self.after(on, to.saturating_sub(1))
                    && before.end(before_key.1) == Some(after_key.1)
                    && before.r#use == after.r#use
                {
                    self.gone(after_key, &mut wrote);
                    self.put(
                        before_key,
                        Run {
                            length: before.length + after.length,
                            r#use: before.r#use,
                        },
                        &mut wrote,
                    );
                }
            }
            Some(r#use) => {
                let (mut start, mut length) = (from, count);
                if let Some((key, run)) = self.before(on, from)
                    && run.end(key.1) == Some(from)
                    && run.r#use == r#use
                {
                    self.gone(key.clone(), &mut wrote);
                    start = key.1;
                    length += run.length;
                }
                if let Some((key, run)) = self.after(on, to.saturating_sub(1))
                    && key.1 == to
                    && run.r#use == r#use
                {
                    self.gone(key, &mut wrote);
                    length += run.length;
                }
                self.put((String::from(on), start), Run { length, r#use }, &mut wrote);
            }
        }
        settled(wrote)
    }

    /// Gives the place at `at` of `on` the use `r#use` (free: no use),
    /// as [`Runs::of`] would make the runs of the places then: a run is
    /// the rows that follow one another in key order, each a place after
    /// the last, with one use. So the run the place lay in is split, a run
    /// that lay across it without holding it is split at it, and the rows
    /// before and after it in key order are joined to it, or to each other
    /// once it is gone, where they follow on with the same use. Answers the
    /// rows written, a few.
    pub fn set(&mut self, on: &str, at: u64, r#use: Option<Use>) -> Vec<Wrote> {
        let mut wrote = Vec::new();
        let new = r#use.filter(|r#use| !is_free(Some(r#use)));
        if let Some((key, run)) = self
            .run_of(on, at)
            .map(|(key, run)| (key.clone(), run.clone()))
        {
            if Some(&run.r#use) == new.as_ref() {
                return wrote;
            }
            self.gone(key.clone(), &mut wrote);
            let before = (at - key.1) / PLACE;
            if before > 0 {
                let left = Run {
                    length: before,
                    r#use: run.r#use.clone(),
                };
                self.put(key.clone(), left, &mut wrote);
            }
            let after = run.length - before - 1;
            if after > 0 {
                let right = Run {
                    length: after,
                    r#use: run.r#use.clone(),
                };
                self.put((String::from(on), at + PLACE), right, &mut wrote);
            }
        } else if new.is_some()
            && let Some((key, run)) = self.before(on, at)
            && run.end(key.1).is_none_or(|end| end > at)
        {
            let left = (at - key.1).div_ceil(PLACE);
            self.gone(key.clone(), &mut wrote);
            self.put(
                key.clone(),
                Run {
                    length: left,
                    r#use: run.r#use.clone(),
                },
                &mut wrote,
            );
            if run.length > left {
                self.put(
                    (String::from(on), key.1 + left * PLACE),
                    Run {
                        length: run.length - left,
                        r#use: run.r#use.clone(),
                    },
                    &mut wrote,
                );
            }
        }
        match new {
            None => {
                if let Some((before_key, before)) = self.before(on, at)
                    && let Some((after_key, after)) = self.after(on, at)
                    && before.end(before_key.1) == Some(after_key.1)
                    && before.r#use == after.r#use
                {
                    self.gone(after_key, &mut wrote);
                    self.put(
                        before_key,
                        Run {
                            length: before.length + after.length,
                            r#use: before.r#use,
                        },
                        &mut wrote,
                    );
                }
            }
            Some(r#use) => {
                let mut start = at;
                let mut length = 1;
                if let Some((key, run)) = self.before(on, at)
                    && run.end(key.1) == Some(at)
                    && run.r#use == r#use
                {
                    self.gone(key.clone(), &mut wrote);
                    start = key.1;
                    length += run.length;
                }
                if let Some((key, run)) = self.after(on, at)
                    && at.checked_add(PLACE) == Some(key.1)
                    && run.r#use == r#use
                {
                    self.gone(key, &mut wrote);
                    length += run.length;
                }
                self.put((String::from(on), start), Run { length, r#use }, &mut wrote);
            }
        }
        settled(wrote)
    }
}

/// `places` as runs: sorted by volume and where they lie, each run as many
/// places side by side as there are, a place named twice once.
pub fn runs_of(places: impl IntoIterator<Item = (String, u64)>) -> Vec<proto::PlaceRun> {
    let places: std::collections::BTreeSet<(String, u64)> = places.into_iter().collect();
    let mut runs: Vec<proto::PlaceRun> = Vec::new();
    for (on, at) in places {
        match runs.last_mut() {
            Some(run)
                if run.on == on
                    && run
                        .length
                        .checked_mul(PLACE)
                        .and_then(|length| run.at.checked_add(length))
                        == Some(at) =>
            {
                run.length += 1;
            }
            _ => runs.push(proto::PlaceRun { on, at, length: 1 }),
        }
    }
    runs
}

/// The places `runs` name, each run's one by one; a place past the end of a
/// volume is not named.
pub fn places_of(runs: &[proto::PlaceRun]) -> impl Iterator<Item = (&str, u64)> {
    runs.iter().flat_map(|run| {
        (0..run.length).map_while(move |n| {
            n.checked_mul(PLACE)
                .and_then(|from| run.at.checked_add(from))
                .map(|at| (run.on.as_str(), at))
        })
    })
}

/// `reported` with the places of a grant (but its first) and of a
/// give-back named by runs, as the fifth rules read them: for a build whose
/// cluster agreed the fifth rules, before it proposes the report.
pub fn by_runs(reported: &mut proto::Reported) {
    use proto::reported::Reported as R;
    match &mut reported.reported {
        Some(R::Granted(granted)) => {
            let also = std::mem::take(&mut granted.also);
            granted
                .runs
                .extend(runs_of(also.into_iter().map(|place| (place.on, place.at))));
        }
        Some(R::GivenBack(given)) => {
            let segments = std::mem::take(&mut given.segments);
            given.runs.extend(runs_of(
                segments.into_iter().map(|place| (place.on, place.at)),
            ));
        }
        _ => {}
    }
}

/// What a write did, each row once as it ends: a row put and then gone is
/// gone, a row gone and then put is put.
fn settled(wrote: Vec<Wrote>) -> Vec<Wrote> {
    let mut last: std::collections::BTreeMap<RunKey, Wrote> = std::collections::BTreeMap::new();
    for one in wrote {
        let key = match &one {
            Wrote::Put(key, _) | Wrote::Gone(key) => key.clone(),
        };
        last.insert(key, one);
    }
    last.into_values().collect()
}

#[cfg(test)]
mod model_tests;
#[cfg(test)]
mod tests;
