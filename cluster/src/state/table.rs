//! A kind of thing in the agreed state held as rows by key, with the indexes
//! it declares, in maps that share every part a copy did not change.

use std::fmt::Debug;
use std::ops::RangeBounds;

use rpds::{RedBlackTreeMapSync, RedBlackTreeSetSync};

use crate::proto;

/// A kind of thing in the agreed state, held as a [`Table`] of rows by key.
///
/// Blob order, for the agreed state written whole as it is today: every row
/// has a number, given at its first put, one more than any number given in
/// its table before. A put of a key already held keeps its row's number, so
/// the row stays where it is. A delete takes the row and its number out, and
/// what follows keeps its order with no gap written. A delete then a put of
/// the same key gives a new number, so the row goes last. The rows are
/// written in number order; a state taken in whole numbers its rows in list
/// order. Numbers are never kept.
pub trait Kind: Sized + 'static {
    /// The kind's field of the agreed state.
    const FIELD: &'static str;
    type Key: Ord + Clone + Debug + Send + Sync + 'static;
    type Row: prost::Message + Default + Clone + PartialEq + Debug + Send + Sync + 'static;
    type Indexes: Indexes<Self>;

    fn key(row: &Self::Row) -> Self::Key;

    /// Whether `row` has a key at all: a kind whose rows can lack what makes
    /// their key (a member without its node) says so, and a state listing
    /// such a row is not taken in.
    fn keyed(row: &Self::Row) -> bool {
        let _ = row;
        true
    }

    /// The kind's list in a bare agreed state, to take it in or give it back.
    fn list(state: &mut proto::State) -> &mut Vec<Self::Row>;
}

/// One index a kind declares: the values a row is found under.
pub trait Index<K: Kind>: 'static {
    const NAME: &'static str;
    /// Whether at most one row may hold a value; a clash is found with
    /// [`Table::clashes`] at the change that would make it.
    const UNIQUE: bool;
    type Value: Ord + Clone + Debug + Send + Sync + 'static;

    fn values(row: &K::Row) -> Vec<Self::Value>;
}

/// The indexes a kind declares, kept with its rows in the same put and
/// delete.
pub trait Indexes<K: Kind>: Default + Clone + PartialEq + Debug + Send + Sync {
    /// What a put that would make two rows hold one value of a unique index
    /// is refused with: `Infallible` for a kind without one, so that its
    /// puts cannot fail, and something the change's code has to answer for
    /// a kind with one.
    type Clash: Debug;

    /// Refuses `row` under `key` if another row holds one of its values
    /// under a unique index.
    fn clash(&self, key: &K::Key, row: &K::Row) -> Result<(), Self::Clash>;
    fn put(&mut self, key: &K::Key, row: &K::Row);
    fn delete(&mut self, key: &K::Key, row: &K::Row);
}

/// A kind that declares no index.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NoIndexes;

impl<K: Kind> Indexes<K> for NoIndexes {
    type Clash = std::convert::Infallible;

    fn clash(&self, _: &K::Key, _: &K::Row) -> Result<(), Self::Clash> {
        Ok(())
    }

    fn put(&mut self, _: &K::Key, _: &K::Row) {}
    fn delete(&mut self, _: &K::Key, _: &K::Row) {}
}

/// A row that would hold a value of a unique index another row holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clash {
    pub index: &'static str,
    /// The key of the row that holds it.
    pub holder: String,
}

/// The rows of a kind by one index's values.
pub struct Entries<K: Kind, I: Index<K>> {
    by: RedBlackTreeMapSync<I::Value, RedBlackTreeSetSync<K::Key>>,
}

impl<K: Kind, I: Index<K>> Entries<K, I> {
    pub fn put(&mut self, key: &K::Key, row: &K::Row) {
        for value in I::values(row) {
            let mut keys = self
                .by
                .get(&value)
                .cloned()
                .unwrap_or_else(RedBlackTreeSetSync::new_sync);
            keys.insert_mut(key.clone());
            self.by.insert_mut(value, keys);
        }
    }

    pub fn delete(&mut self, key: &K::Key, row: &K::Row) {
        for value in I::values(row) {
            if let Some(keys) = self.by.get(&value) {
                let mut keys = keys.clone();
                keys.remove_mut(key);
                match keys.is_empty() {
                    true => self.by.remove_mut(&value),
                    false => {
                        self.by.insert_mut(value, keys);
                        true
                    }
                };
            }
        }
    }

    fn keys(&self, values: impl RangeBounds<I::Value>) -> impl Iterator<Item = &K::Key> {
        self.by.range(values).flat_map(|(_, keys)| keys.iter())
    }

    /// Every value and the keys under it, for the tests that hold the index
    /// against a scan.
    #[cfg(test)]
    pub(crate) fn all(&self) -> Vec<(I::Value, Vec<K::Key>)> {
        self.by
            .iter()
            .map(|(value, keys)| (value.clone(), keys.iter().cloned().collect()))
            .collect()
    }

    /// For a unique index: the clash `row` under `key` would make.
    pub fn clash(&self, key: &K::Key, row: &K::Row) -> Result<(), Clash> {
        if !I::UNIQUE {
            return Ok(());
        }
        match I::values(row)
            .iter()
            .flat_map(|value| self.holding(value))
            .find(|held| *held != key)
        {
            Some(holder) => Err(Clash {
                index: I::NAME,
                holder: format!("{holder:?}"),
            }),
            None => Ok(()),
        }
    }

    /// The keys holding `value`.
    pub fn holding(&self, value: &I::Value) -> impl Iterator<Item = &K::Key> {
        self.by.get(value).into_iter().flat_map(|keys| keys.iter())
    }
}

impl<K: Kind, I: Index<K>> Default for Entries<K, I> {
    fn default() -> Self {
        Self {
            by: RedBlackTreeMapSync::new_sync(),
        }
    }
}

impl<K: Kind, I: Index<K>> Clone for Entries<K, I> {
    fn clone(&self) -> Self {
        Self {
            by: self.by.clone(),
        }
    }
}

impl<K: Kind, I: Index<K>> PartialEq for Entries<K, I> {
    fn eq(&self, other: &Self) -> bool {
        self.by == other.by
    }
}

impl<K: Kind, I: Index<K>> Debug for Entries<K, I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.by.iter()).finish()
    }
}

/// How many rows hold each value of one index: an aggregate kept in the same
/// put and delete as the rows, never worked out by going through them.
pub struct Counted<K: Kind, I: Index<K>> {
    counts: RedBlackTreeMapSync<I::Value, u64>,
}

impl<K: Kind, I: Index<K>> Counted<K, I> {
    pub fn put(&mut self, _: &K::Key, row: &K::Row) {
        for value in I::values(row) {
            let count = self.counts.get(&value).copied().unwrap_or(0);
            self.counts.insert_mut(value, count + 1);
        }
    }

    pub fn delete(&mut self, _: &K::Key, row: &K::Row) {
        for value in I::values(row) {
            match self.counts.get(&value).copied() {
                Some(1) | None => {
                    self.counts.remove_mut(&value);
                }
                Some(count) => self.counts.insert_mut(value, count - 1),
            }
        }
    }

    /// How many rows hold `value`.
    pub fn count(&self, value: &I::Value) -> u64 {
        self.counts.get(value).copied().unwrap_or(0)
    }
}

impl<K: Kind, I: Index<K>> Default for Counted<K, I> {
    fn default() -> Self {
        Self {
            counts: RedBlackTreeMapSync::new_sync(),
        }
    }
}

impl<K: Kind, I: Index<K>> Clone for Counted<K, I> {
    fn clone(&self) -> Self {
        Self {
            counts: self.counts.clone(),
        }
    }
}

impl<K: Kind, I: Index<K>> PartialEq for Counted<K, I> {
    fn eq(&self, other: &Self) -> bool {
        self.counts == other.counts
    }
}

impl<K: Kind, I: Index<K>> Debug for Counted<K, I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.counts.iter()).finish()
    }
}

/// The indexes of a kind that hold the entries of index `I`.
pub trait Has<K: Kind, I: Index<K>> {
    fn entries(&self) -> &Entries<K, I>;
}

/// The indexes of a kind that hold the counts of index `I`.
pub trait Counts<K: Kind, I: Index<K>> {
    fn counted(&self) -> &Counted<K, I>;
}

/// What reads and writes a table had since its counts were last taken, for
/// the tests that prove a change costs by what it touches.
#[cfg(any(test, feature = "counted"))]
#[derive(Debug, Default)]
pub struct Tally {
    pub read: std::sync::atomic::AtomicU64,
    pub written: std::sync::atomic::AtomicU64,
    /// Reads that went through every row of the kind.
    pub walks: std::sync::atomic::AtomicU64,
}

/// What a table's reads and writes came to: see [`Tally`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cost {
    pub read: u64,
    pub written: u64,
    pub walks: u64,
}

/// A kind's rows by key, in blob order, with the indexes it declares.
pub struct Table<K: Kind> {
    rows: RedBlackTreeMapSync<K::Key, (u64, K::Row)>,
    order: RedBlackTreeMapSync<u64, K::Key>,
    next: u64,
    indexes: K::Indexes,
    #[cfg(any(test, feature = "counted"))]
    tally: std::sync::Arc<Tally>,
}

impl<K: Kind> Default for Table<K> {
    fn default() -> Self {
        Self {
            rows: RedBlackTreeMapSync::new_sync(),
            order: RedBlackTreeMapSync::new_sync(),
            next: 0,
            indexes: K::Indexes::default(),
            #[cfg(any(test, feature = "counted"))]
            tally: std::sync::Arc::default(),
        }
    }
}

impl<K: Kind> Clone for Table<K> {
    fn clone(&self) -> Self {
        Self {
            rows: self.rows.clone(),
            order: self.order.clone(),
            next: self.next,
            indexes: self.indexes.clone(),
            #[cfg(any(test, feature = "counted"))]
            tally: std::sync::Arc::clone(&self.tally),
        }
    }
}

/// Two tables are the same when they hold the same rows in the same blob
/// order, whatever numbers they gave them.
impl<K: Kind> PartialEq for Table<K> {
    fn eq(&self, other: &Self) -> bool {
        self.rows.size() == other.rows.size() && self.ordered().eq(other.ordered())
    }
}

impl<K: Kind> Debug for Table<K> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.ordered()).finish()
    }
}

/// Two rows of one key in a list taken in whole: the kind's key is not what
/// tells its things apart.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{field}: two rows of key {key}")]
pub struct SameKey {
    pub field: &'static str,
    pub key: String,
}

impl<K: Kind> Table<K> {
    /// The table of `rows`, in their order.
    pub(crate) fn of(rows: Vec<K::Row>) -> Result<Self, SameKey> {
        let mut table = Self::default();
        for row in rows {
            if !K::keyed(&row) {
                return Err(SameKey {
                    field: K::FIELD,
                    key: String::from("none: a row without a key"),
                });
            }
            let key = K::key(&row);
            if table.rows.contains_key(&key) {
                return Err(SameKey {
                    field: K::FIELD,
                    key: format!("{key:?}"),
                });
            }
            if let Err(clash) = table.put(row) {
                return Err(SameKey {
                    field: K::FIELD,
                    key: format!(
                        "{key:?}, whose value of its unique index {clash:?} another row holds"
                    ),
                });
            }
        }
        Ok(table)
    }

    /// The rows in blob order, given out whole.
    pub(crate) fn into_rows(self) -> Vec<K::Row> {
        self.ordered().cloned().collect()
    }

    /// The rows in blob order, for the encoder: not a read of the state.
    pub(super) fn ordered_rows(&self) -> impl Iterator<Item = &K::Row> {
        self.ordered()
    }

    fn ordered(&self) -> impl Iterator<Item = &K::Row> {
        self.order
            .iter()
            .filter_map(|(_, key)| self.rows.get(key).map(|(_, row)| row))
    }

    #[cfg(any(test, feature = "counted"))]
    fn tallied(&self, read: u64, written: u64, walks: u64) {
        use std::sync::atomic::Ordering::Relaxed;
        self.tally.read.fetch_add(read, Relaxed);
        self.tally.written.fetch_add(written, Relaxed);
        self.tally.walks.fetch_add(walks, Relaxed);
    }

    #[cfg(not(any(test, feature = "counted")))]
    fn tallied(&self, _: u64, _: u64, _: u64) {}

    /// The reads and writes since the last time they were taken.
    #[cfg(any(test, feature = "counted"))]
    pub fn cost(&self) -> Cost {
        use std::sync::atomic::Ordering::Relaxed;
        Cost {
            read: self.tally.read.swap(0, Relaxed),
            written: self.tally.written.swap(0, Relaxed),
            walks: self.tally.walks.swap(0, Relaxed),
        }
    }

    pub fn get(&self, key: &K::Key) -> Option<&K::Row> {
        self.tallied(1, 0, 0);
        self.rows.get(key).map(|(_, row)| row)
    }

    pub fn len(&self) -> usize {
        self.rows.size()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The rows whose keys are in `keys`, in key order: a start key and a
    /// limit (`take`) page through them.
    pub fn scan(&self, keys: impl RangeBounds<K::Key>) -> impl Iterator<Item = &K::Row> {
        self.rows.range(keys).map(|(_, (_, row))| {
            self.tallied(1, 0, 0);
            row
        })
    }

    /// The rows found under index `I`'s values in `values`, in the order of
    /// the values and then of the keys.
    pub fn by<I: Index<K>>(
        &self,
        values: impl RangeBounds<I::Value>,
    ) -> impl Iterator<Item = &K::Row>
    where
        K::Indexes: Has<K, I>,
    {
        self.indexes
            .entries()
            .keys(values)
            .filter_map(|key| self.get(key))
    }

    /// Index `I`'s entries as they are held, for the tests.
    #[cfg(test)]
    pub(crate) fn entries<I: Index<K>>(&self) -> Vec<(I::Value, Vec<K::Key>)>
    where
        K::Indexes: Has<K, I>,
    {
        self.indexes.entries().all()
    }

    /// The rows found under index `I`'s values in `values`, in blob order:
    /// for a reader that takes the first of several, as a walk of the list
    /// would have.
    pub fn by_in_order<I: Index<K>>(
        &self,
        values: impl RangeBounds<I::Value>,
    ) -> impl Iterator<Item = &K::Row>
    where
        K::Indexes: Has<K, I>,
    {
        let mut found: Vec<(u64, &K::Row)> = self
            .indexes
            .entries()
            .keys(values)
            .filter_map(|key| {
                self.tallied(1, 0, 0);
                self.rows.get(key).map(|(number, row)| (*number, row))
            })
            .collect();
        found.sort_by_key(|(number, _)| *number);
        found.dedup_by_key(|(number, _)| *number);
        found.into_iter().map(|(_, row)| row)
    }

    /// How many rows hold `value` of the counted index `I`.
    pub fn count<I: Index<K>>(&self, value: &I::Value) -> u64
    where
        K::Indexes: Counts<K, I>,
    {
        self.tallied(1, 0, 0);
        self.indexes.counted().count(value)
    }

    /// The row other than `key`'s that already holds a value `row` would
    /// hold under the unique index `I`, if any.
    pub fn clashes<I: Index<K>>(&self, key: &K::Key, row: &K::Row) -> Option<&K::Row>
    where
        K::Indexes: Has<K, I>,
    {
        I::values(row)
            .iter()
            .flat_map(|value| self.indexes.entries().holding(value))
            .find(|held| *held != key)
            .and_then(|held| self.get(held))
    }

    /// Every row in blob order: a walk of the whole kind, which a change is
    /// never to need once its reads go through keys and indexes.
    pub fn in_order(&self) -> impl Iterator<Item = &K::Row> {
        self.tallied(0, 0, 1);
        self.ordered()
    }

    /// Puts `row` under its key: one already held keeps its place in blob
    /// order, a new one goes last. Answers the row it replaced; refused, with
    /// nothing changed, when another row holds one of its values under a
    /// unique index.
    pub(crate) fn put(
        &mut self,
        row: K::Row,
    ) -> Result<Option<K::Row>, <K::Indexes as Indexes<K>>::Clash> {
        self.tallied(0, 1, 0);
        let key = K::key(&row);
        self.indexes.clash(&key, &row)?;
        let (number, before) = match self.rows.get(&key) {
            Some((number, before)) => (*number, Some(before.clone())),
            None => {
                let number = self.next;
                self.next += 1;
                self.order.insert_mut(number, key.clone());
                (number, None)
            }
        };
        if let Some(before) = &before {
            self.indexes.delete(&key, before);
        }
        self.indexes.put(&key, &row);
        self.rows.insert_mut(key, (number, row));
        Ok(before)
    }

    /// Takes the row of `key` out, with its place in blob order.
    pub(crate) fn delete(&mut self, key: &K::Key) -> Option<K::Row> {
        self.tallied(0, 1, 0);
        let (number, row) = self.rows.get(key).cloned()?;
        self.indexes.delete(key, &row);
        self.rows.remove_mut(key);
        self.order.remove_mut(&number);
        Some(row)
    }
}
