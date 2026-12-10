//! What the writes to a state's tables touched since it was last asked, kind
//! by kind, for what follows a change and for keeping only what changed.

use std::any::Any;
use std::collections::BTreeMap;

use super::table::Kind;

/// What a kind's rows came to since the last take.
#[derive(Debug, Clone, PartialEq)]
pub enum Rows<K: Kind> {
    /// The kind was taken in whole (a state loaded, a snapshot installed):
    /// every row counts as touched.
    Whole,
    /// Each key written, with its row before the first write and after the
    /// last (`None` where there was none).
    Changed(BTreeMap<K::Key, (Option<K::Row>, Option<K::Row>)>),
}

/// What every kind's rows came to since the last take.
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
        before: Option<K::Row>,
        after: Option<K::Row>,
    ) {
        let rows = self
            .kinds
            .entry(K::FIELD)
            .or_insert_with(|| Box::new(Rows::<K>::Changed(BTreeMap::new())))
            .downcast_mut::<Rows<K>>()
            .expect("a kind's field names that kind alone");
        if let Rows::Changed(changed) = rows {
            changed
                .entry(key)
                .and_modify(|(_, last)| *last = after.clone())
                .or_insert((before, after));
        }
    }
}

impl std::fmt::Debug for Touched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.kinds.keys()).finish()
    }
}
