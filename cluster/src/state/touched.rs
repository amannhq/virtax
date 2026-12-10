//! What the writes to a state's tables touched since it was last asked, kind
//! by kind: what a store that keeps each row at its place has to write to
//! follow a change, and nothing more.

use std::any::Any;
use std::collections::BTreeMap;

use super::table::Kind;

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

/// What a kind's rows came to since the last take.
pub enum Rows<K: Kind> {
    /// The kind was taken in whole (a state loaded, a snapshot installed):
    /// every row counts as touched.
    Whole,
    /// Each key written whose row or place is not what it was.
    Changed(Written<K>),
}

impl<K: Kind> Clone for Rows<K> {
    fn clone(&self) -> Self {
        match self {
            Self::Whole => Self::Whole,
            Self::Changed(changed) => Self::Changed(changed.clone()),
        }
    }
}

impl<K: Kind> PartialEq for Rows<K> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Whole, Self::Whole) => true,
            (Self::Changed(one), Self::Changed(other)) => one == other,
            _ => false,
        }
    }
}

impl<K: Kind> std::fmt::Debug for Rows<K> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Whole => f.write_str("Whole"),
            Self::Changed(changed) => f.debug_map().entries(changed.iter()).finish(),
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
    kinds: BTreeMap<&'static str, Box<dyn Any + Send + Sync>>,
}

impl Touched {
    /// What `K`'s rows came to; `None` when none was touched.
    pub fn of<K: Kind>(&self) -> Option<&Rows<K>> {
        self.kinds
            .get(K::FIELD)
            .and_then(|rows| rows.downcast_ref::<Rows<K>>())
    }

    /// The kinds touched, by field, in order.
    pub fn kinds(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.kinds.keys().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
    }

    pub(super) fn whole<K: Kind>(&mut self) {
        self.kinds.insert(K::FIELD, Box::new(Rows::<K>::Whole));
    }

    pub(super) fn wrote<K: Kind>(
        &mut self,
        key: K::Key,
        before: Option<Placed<K::Row>>,
        after: Option<Placed<K::Row>>,
    ) {
        let rows = self
            .kinds
            .entry(K::FIELD)
            .or_insert_with(|| Box::new(Rows::<K>::Changed(BTreeMap::new())))
            .downcast_mut::<Rows<K>>()
            .expect("a kind's field names that kind alone");
        let Rows::Changed(changed) = rows else {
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
            self.kinds.remove(K::FIELD);
        }
    }
}

impl std::fmt::Debug for Touched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.kinds.keys()).finish()
    }
}
