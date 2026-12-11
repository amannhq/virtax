//! What the writes to a state's tables touched since it was last asked, kind
//! by kind: what a store that keeps each row at its place has to write to
//! follow a change, and nothing more.

use std::collections::BTreeMap;

use super::kinds::{Accounts, Held};
use super::listed::Listing;
use super::places::PoolPlaces;
use super::table::Kind;
use crate::proto;

/// A row with the number of its place in blob order. Rows are written in
/// the order of these numbers, so a row put again keeps its number and a row
/// taken out and put back gets a new, last one.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed<R> {
    pub at: u64,
    pub row: R,
}

/// One key's row, at its place, before the first write since the last take
/// and after the last one: `None` where there was none.
#[derive(Debug, Clone, PartialEq)]
pub struct Wrote<R> {
    pub before: Option<Placed<R>>,
    pub after: Option<Placed<R>>,
}

/// Each key written whose row or place is not what it was.
pub type Written<K> = BTreeMap<<K as Kind>::Key, Wrote<<K as Kind>::Row>>;

/// What a kind's rows came to since the last take, by `Key`.
pub enum Changes<Key, Row> {
    /// The kind was taken in whole (a state loaded, a snapshot installed):
    /// every row counts as touched.
    Whole,
    /// Each key written whose row or place is not what it was.
    Changed(BTreeMap<Key, Wrote<Row>>),
}

/// What a kind held as a table came to since the last take.
pub type Rows<K> = Changes<<K as Kind>::Key, <K as Kind>::Row>;

/// What a kind held as a list came to since the last take, by position: a
/// row put last is one with nothing before it, and a row's place is its
/// position.
pub type Positions<L> = Changes<u64, <L as Listing>::Row>;

impl<Key: Clone, Row: Clone> Clone for Changes<Key, Row> {
    fn clone(&self) -> Self {
        match self {
            Self::Whole => Self::Whole,
            Self::Changed(changed) => Self::Changed(changed.clone()),
        }
    }
}

impl<Key: PartialEq, Row: PartialEq> PartialEq for Changes<Key, Row> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Whole, Self::Whole) => true,
            (Self::Changed(one), Self::Changed(other)) => one == other,
            _ => false,
        }
    }
}

impl<Key: std::fmt::Debug, Row: std::fmt::Debug> std::fmt::Debug for Changes<Key, Row> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Whole => f.write_str("Whole"),
            Self::Changed(changed) => f.debug_map().entries(changed.iter()).finish(),
        }
    }
}

impl<Key: Ord + Clone, Row: PartialEq + Clone> Changes<Key, Row> {
    /// Notes `key`'s row, at its place, as `before` it was first written
    /// since the last take and `after` the last write; a key that came back
    /// to what it was is dropped, and so is a kind with no key left.
    fn wrote(
        rows: &mut Option<Self>,
        key: Key,
        before: Option<Placed<Row>>,
        after: Option<Placed<Row>>,
    ) {
        let Self::Changed(changed) = rows.get_or_insert_with(|| Self::Changed(BTreeMap::new()))
        else {
            return;
        };
        let wrote = changed
            .entry(key.clone())
            .and_modify(|wrote| wrote.after = after.clone())
            .or_insert(Wrote { before, after });
        if wrote.before == wrote.after {
            changed.remove(&key);
        }
        if changed.is_empty() {
            *rows = None;
        }
    }
}

/// What every kind's rows came to since the last take: for a store that
/// keeps each row at its place, so that it writes a change's rows and no
/// other. A copy of the rows before, with each key's `before` taken out and
/// its `after` put in at its place, is the rows after, row for row and place
/// for place. [`crate::apply::apply_noting`] takes it as every change ends,
/// so it holds one change; it never holds more keys than there were rows
/// before and after, as a key whose row and place came back to what they
/// were is dropped.
#[derive(Default)]
pub struct Touched {
    accounts: Option<Rows<Accounts>>,
    places: Option<Positions<PoolPlaces>>,
}

impl Touched {
    /// What `K`'s rows came to; `None` when none was touched.
    pub fn of<K: Held>(&self) -> Option<&Rows<K>> {
        K::touched(self).as_ref()
    }

    /// The kinds touched, by field, in order.
    pub fn kinds(&self) -> impl Iterator<Item = &'static str> + '_ {
        [
            self.accounts.is_some().then_some(Accounts::FIELD),
            self.places.is_some().then_some(PoolPlaces::FIELD),
        ]
        .into_iter()
        .flatten()
    }

    pub fn is_empty(&self) -> bool {
        self.kinds().next().is_none()
    }

    pub(super) fn whole<K: Held>(&mut self) {
        *K::touched_mut(self) = Some(Changes::Whole);
    }

    pub(super) fn wrote<K: Held>(
        &mut self,
        key: K::Key,
        before: Option<Placed<K::Row>>,
        after: Option<Placed<K::Row>>,
    ) {
        Changes::wrote(K::touched_mut(self), key, before, after);
    }

    /// What the pool's places came to; `None` when none was touched.
    pub fn places(&self) -> Option<&Positions<PoolPlaces>> {
        self.places.as_ref()
    }

    pub(super) fn places_whole(&mut self) {
        self.places = Some(Changes::Whole);
    }

    pub(super) fn placed(
        &mut self,
        position: u64,
        before: Option<proto::Segment>,
        after: Option<proto::Segment>,
    ) {
        let at = |row| Placed { at: position, row };
        Changes::wrote(&mut self.places, position, before.map(at), after.map(at));
    }

    pub(super) fn accounts(&self) -> &Option<Rows<Accounts>> {
        &self.accounts
    }

    pub(super) fn accounts_mut(&mut self) -> &mut Option<Rows<Accounts>> {
        &mut self.accounts
    }
}

impl std::fmt::Debug for Touched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.kinds()).finish()
    }
}
