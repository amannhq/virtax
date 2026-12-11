//! What is worked out from the rows of several kinds together: the hook a
//! kind's writes feed, beside the indexes, which belong to one kind each.
//! Like an index, a derivation is built again whenever a state is taken in,
//! kept in the same put and delete as the rows that feed it, and never
//! kept nor agreed, so adding one needs no migration and no raise of the
//! rules unless an outcome comes to depend on it.

use std::collections::BTreeSet;

use rpds::{RedBlackTreeMapSync, RedBlackTreeSetSync};

use crate::proto;

/// How many rows stand for each value: a count kept as rows are put and
/// deleted, whose copies share every part they did not change.
pub struct Counted<V: Ord + Clone> {
    counts: RedBlackTreeMapSync<V, u64>,
    /// While a whole state is taken in: the counts gathered in a plain map,
    /// made shared once by [`Counted::gathered`].
    gathering: Option<std::collections::BTreeMap<V, u64>>,
}

impl<V: Ord + Clone> Counted<V> {
    /// One more row stands for `value`.
    pub fn add(&mut self, value: V) {
        let Self { counts, gathering } = self;
        if let Some(gathering) = gathering {
            *gathering
                .entry(value)
                .or_insert_with_key(|value| counts.get(value).copied().unwrap_or(0)) += 1;
            return;
        }
        let count = self.counts.get(&value).copied().unwrap_or(0);
        self.counts.insert_mut(value, count + 1);
    }

    /// One row fewer stands for `value`; a value no row stands for is gone.
    ///
    /// # Panics
    ///
    /// When no row stood for `value`: what feeds the count fed it a row it
    /// never added, so the count is out of step with the rows. The panic
    /// ends the task applying the change, and the node's raft stops as on any
    /// fault of its state machine: it applies, votes and answers no more, and
    /// its state stays as it stood, the change perhaps half applied (the
    /// write that fed the count is not made: a state works out what a write
    /// feeds on a copy before it writes). Started
    /// again, the node applies that change again and panics again; every node
    /// of one build does the same at the same change, since the rows are the
    /// same on all of them. The count's own tests and every feeder's are what
    /// keep it from happening.
    pub fn take(&mut self, value: &V) {
        let Self { counts, gathering } = self;
        if let Some(gathering) = gathering {
            let count = match gathering.get_mut(value) {
                Some(count) => count,
                None => gathering
                    .entry(value.clone())
                    .or_insert(counts.get(value).copied().unwrap_or(0)),
            };
            *count = count
                .checked_sub(1)
                .expect("a count taken from a value no row stood for");
            return;
        }
        match self.counts.get(value).copied() {
            Some(1) => {
                self.counts.remove_mut(value);
            }
            Some(count) => {
                self.counts.insert_mut(value.clone(), count - 1);
            }
            None => panic!("a count taken from a value no row stood for"),
        }
    }

    /// An empty count that gathers in a plain map, for a whole state taken
    /// in: read nothing of it before [`Counted::gathered`] makes it.
    pub(super) fn gathering() -> Self {
        Self {
            counts: RedBlackTreeMapSync::new_sync(),
            gathering: Some(std::collections::BTreeMap::new()),
        }
    }

    /// The same count, gathering what is added and taken from now in a
    /// plain map of the counts it changes, for a write of many rows: read
    /// nothing of it before [`Counted::gathered`] makes it.
    pub(super) fn gather(&mut self) {
        self.gathering
            .get_or_insert_with(std::collections::BTreeMap::new);
    }

    /// What was gathered, made shared once: the same counts as each value
    /// added and taken one at a time.
    pub(super) fn gathered(mut self) -> Self {
        if let Some(gathering) = self.gathering.take() {
            for (value, count) in gathering {
                if count == 0 {
                    self.counts.remove_mut(&value);
                } else {
                    self.counts.insert_mut(value, count);
                }
            }
        }
        self
    }

    /// How many rows stand for `value`.
    pub fn count(&self, value: &V) -> u64 {
        super::table::tally(1, 0, 0);
        self.counts.get(value).copied().unwrap_or(0)
    }

    /// Whether some row stands for `value`.
    pub fn holds(&self, value: &V) -> bool {
        self.count(value) > 0
    }

    /// How many values some row stands for.
    pub fn len(&self) -> usize {
        self.counts.size()
    }

    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }

    /// Every value some row stands for, with its count, in value order: a
    /// walk of the whole count.
    pub fn values(&self) -> impl Iterator<Item = (&V, u64)> {
        super::table::tally(0, 0, 1);
        self.counts.iter().map(|(value, count)| (value, *count))
    }

    /// Moves a row from the values `gone` to the values `made`.
    pub fn moved(&mut self, gone: impl IntoIterator<Item = V>, made: impl IntoIterator<Item = V>) {
        for value in made {
            self.add(value);
        }
        for value in gone {
            self.take(&value);
        }
    }
}

impl<V: Ord + Clone> Default for Counted<V> {
    fn default() -> Self {
        Self {
            counts: RedBlackTreeMapSync::new_sync(),
            gathering: None,
        }
    }
}

impl<V: Ord + Clone> Clone for Counted<V> {
    fn clone(&self) -> Self {
        Self {
            counts: self.counts.clone(),
            gathering: self.gathering.clone(),
        }
    }
}

impl<V: Ord + Clone> PartialEq for Counted<V> {
    fn eq(&self, other: &Self) -> bool {
        self.counts == other.counts && self.gathering == other.gathering
    }
}

impl<V: Ord + Clone + std::fmt::Debug> std::fmt::Debug for Counted<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.counts.iter()).finish()
    }
}

/// What was taken of points that have no row of their own (hidden points,
/// and points removed since), by the point: what the pool's collection
/// looks through for what nothing keeps any more. Fed by the points and by
/// what was taken of them, each by its key alone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unpointed {
    points: Counted<String>,
    taken: Counted<String>,
    alone: Counted<String>,
}

impl Unpointed {
    /// Empty and gathering, for a whole state taken in: what is alone is
    /// worked out once both kinds are gathered.
    fn gathering() -> Self {
        Self {
            points: Counted::gathering(),
            taken: Counted::gathering(),
            alone: Counted::default(),
        }
    }

    /// What was gathered, made shared once, with what is alone worked out.
    fn gathered(self) -> Self {
        let points = self.points.gathered();
        let taken = self.taken.gathered();
        let mut alone = Counted::gathering();
        for point in taken.counts.keys() {
            if !points.counts.contains_key(point) {
                alone.add(point.clone());
            }
        }
        Self {
            points,
            taken,
            alone: alone.gathered(),
        }
    }

    fn gathering_now(&self) -> bool {
        self.points.gathering.is_some()
    }

    /// A point's row under `before` is replaced by one under `after`.
    pub(super) fn point(&mut self, before: Option<&String>, after: Option<&String>) {
        if let Some(point) = before {
            self.points.take(point);
            if !self.gathering_now() && self.taken.counts.contains_key(point) {
                self.alone.add(point.clone());
            }
        }
        if let Some(point) = after {
            self.points.add(point.clone());
            if !self.gathering_now() && self.alone.counts.contains_key(point) {
                self.alone.take(point);
            }
        }
    }

    /// What was taken of the point `before` is replaced by what was taken
    /// of the point `after`.
    pub(super) fn taken(&mut self, before: Option<&String>, after: Option<&String>) {
        if let Some(point) = before {
            self.taken.take(point);
            if !self.gathering_now() && self.alone.counts.contains_key(point) {
                self.alone.take(point);
            }
        }
        if let Some(point) = after {
            self.taken.add(point.clone());
            if !self.gathering_now() && !self.points.counts.contains_key(point) {
                self.alone.add(point.clone());
            }
        }
    }

    /// The points what was taken of has no row of its own, in their order:
    /// one read each.
    pub fn alone(&self) -> impl Iterator<Item = &String> {
        self.alone
            .counts
            .keys()
            .inspect(|_| super::table::tally(1, 0, 0))
    }
}

/// A stored layer as the rows that refer to it name it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayerRef {
    Disk(String),
    Memory(String),
    State(String),
}

impl LayerRef {
    pub fn of(name: &proto::StoredLayerName) -> Option<Self> {
        use proto::stored_layer_name::Name;
        match name.name.as_ref()? {
            Name::Disk(name) => Some(Self::Disk(name.clone())),
            Name::Memory(name) => Some(Self::Memory(name.clone())),
            Name::State(point) => Some(Self::State(point.clone())),
        }
    }
}

/// What the pool's collection reads of the stored layers: how many rows
/// refer to each layer (volumes' chains and images; points taken and
/// machines' regions; points, points taken and what is carried), how many
/// of the pool's places are held or sealed for it, which stored layers
/// there are, and from those two sets kept as every row is written:
/// - unkept: the stored layers no row refers to and no place names, whose
///   row a collection takes out or makes not whole (those with no worker
///   holding them, or whole);
/// - abandoned: the layers no row refers to that places still name, whose
///   places a collection frees.
///
/// So a collection reads what it changes and walks no kind.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerUse {
    referred: Counted<LayerRef>,
    placed: Counted<LayerRef>,
    /// Each stored layer with a name, and whether a collection changes it
    /// when nothing keeps it: no worker holds it, or it is whole.
    stored: RedBlackTreeMapSync<LayerRef, bool>,
    /// How many stored layers have no name at all: a collection takes
    /// each out.
    absent: u64,
    unkept: RedBlackTreeSetSync<LayerRef>,
    abandoned: RedBlackTreeSetSync<LayerRef>,
    /// While the counts gather: the layers whose sets are worked out once
    /// they are made.
    deferred: Option<BTreeSet<LayerRef>>,
}

impl LayerUse {
    fn gathering() -> Self {
        Self {
            referred: Counted::gathering(),
            placed: Counted::gathering(),
            deferred: Some(BTreeSet::new()),
            ..Self::default()
        }
    }

    fn gather(&mut self) {
        self.referred.gather();
        self.placed.gather();
        self.deferred.get_or_insert_with(BTreeSet::new);
    }

    fn gathered(mut self) -> Self {
        self.referred = self.referred.gathered();
        self.placed = self.placed.gathered();
        for layer in self.deferred.take().unwrap_or_default() {
            self.settle(&layer);
        }
        self
    }

    /// `layer`'s count or row changed: its place in the two sets now, or
    /// once the counts are made.
    fn touch(&mut self, layer: &LayerRef) {
        match &mut self.deferred {
            Some(deferred) => {
                deferred.insert(layer.clone());
            }
            None => self.settle(layer),
        }
    }

    fn settle(&mut self, layer: &LayerRef) {
        let referred = self.referred.holds(layer);
        let placed = self.placed.holds(layer);
        match self.stored.get(layer) == Some(&true) && !referred && !placed {
            true => self.unkept.insert_mut(layer.clone()),
            false => {
                self.unkept.remove_mut(layer);
            }
        }
        match placed && !referred {
            true => self.abandoned.insert_mut(layer.clone()),
            false => {
                self.abandoned.remove_mut(layer);
            }
        }
    }

    /// One more row refers to `layer`.
    pub fn add(&mut self, layer: LayerRef) {
        self.referred.add(layer.clone());
        self.touch(&layer);
    }

    /// One row fewer refers to `layer`.
    pub fn take(&mut self, layer: &LayerRef) {
        self.referred.take(layer);
        self.touch(layer);
    }

    /// A row that referred to `gone` refers to `made` now.
    pub fn moved(
        &mut self,
        gone: impl IntoIterator<Item = LayerRef>,
        made: impl IntoIterator<Item = LayerRef>,
    ) {
        let made: Vec<LayerRef> = made.into_iter().collect();
        let gone: Vec<LayerRef> = gone.into_iter().collect();
        self.referred
            .moved(gone.iter().cloned(), made.iter().cloned());
        for layer in made.iter().chain(&gone) {
            self.touch(layer);
        }
    }

    /// A place held or sealed for `gone` is now for `made`.
    pub(super) fn placed_moved(&mut self, gone: Option<LayerRef>, made: Option<LayerRef>) {
        if gone == made {
            return;
        }
        self.placed.moved(gone.clone(), made.clone());
        for layer in gone.iter().chain(&made) {
            self.touch(layer);
        }
    }

    /// A stored layer's row `before` is replaced by `after`.
    pub(super) fn stored_moved(
        &mut self,
        before: Option<&proto::StoredLayer>,
        after: Option<&proto::StoredLayer>,
    ) {
        for (row, made) in [(before, false), (after, true)] {
            let Some(row) = row else { continue };
            let Some(name) = row.layer.as_ref() else {
                match made {
                    true => self.absent += 1,
                    false => self.absent -= 1,
                }
                continue;
            };
            let Some(layer) = LayerRef::of(name) else {
                continue;
            };
            match made {
                true => {
                    self.stored
                        .insert_mut(layer.clone(), row.here.is_empty() || row.whole);
                }
                false => {
                    self.stored.remove_mut(&layer);
                }
            }
            self.touch(&layer);
        }
    }

    /// How many rows refer to `layer`.
    pub fn count(&self, layer: &LayerRef) -> u64 {
        self.referred.count(layer)
    }

    /// Whether some row refers to `layer`.
    pub fn holds(&self, layer: &LayerRef) -> bool {
        self.referred.holds(layer)
    }

    /// Whether no row refers to any layer.
    pub fn is_empty(&self) -> bool {
        self.referred.is_empty()
    }

    /// The stored layers no row refers to and no place names, that a
    /// collection changes, in their order: one read each.
    pub fn unkept(&self) -> impl Iterator<Item = &LayerRef> {
        self.unkept.iter().inspect(|_| super::table::tally(1, 0, 0))
    }

    /// The layers no row refers to whose places are still held or sealed,
    /// in their order: one read each.
    pub fn abandoned(&self) -> impl Iterator<Item = &LayerRef> {
        self.abandoned
            .iter()
            .inspect(|_| super::table::tally(1, 0, 0))
    }

    /// Whether some stored layer has no name at all.
    pub fn any_absent(&self) -> bool {
        self.absent > 0
    }
}

/// Everything worked out from the rows of several kinds: fed by every held
/// kind's writes ([`Feeds::feed`](super::Feeds::feed)) and by every row when
/// a state is taken in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Derived {
    /// The stored layers some row refers to, with how many rows do: what
    /// the pool's collection asks of a layer (apply::pool's `Referenced`).
    /// Fed, as their kinds become tables: disk layers by volumes' chains
    /// and images; memory layers by points taken and machines' regions;
    /// state layers by points, points taken and what is carried.
    pub(super) layers: LayerUse,
    /// What was taken of points that have no row of their own.
    pub(super) unpointed: Unpointed,
    /// Accounts by directory, fed by the accounts table: the hook's own
    /// proof until a real feeder is converted.
    #[cfg(test)]
    pub(super) directories: Counted<String>,
}

impl Derived {
    /// Everything derived, empty and gathering, for a whole state taken in:
    /// read nothing of it before [`Derived::gathered`] makes it.
    pub(super) fn gathering() -> Self {
        Self {
            layers: LayerUse::gathering(),
            unpointed: Unpointed::gathering(),
            #[cfg(test)]
            directories: Counted::gathering(),
        }
    }

    /// The same, gathering what a write of many rows feeds: read nothing
    /// of it before [`Derived::gathered`] makes it.
    pub(super) fn gather(mut self) -> Self {
        self.layers.gather();
        #[cfg(test)]
        self.directories.gather();
        self
    }

    /// What was gathered, made shared once.
    pub(super) fn gathered(self) -> Self {
        Self {
            layers: self.layers.gathered(),
            unpointed: self.unpointed.gathered(),
            #[cfg(test)]
            directories: self.directories.gathered(),
        }
    }
}

impl Derived {
    /// What was taken of points that have no row of their own.
    pub fn unpointed(&self) -> &Unpointed {
        &self.unpointed
    }
}

/// What the pool's collection asks: every kind that refers to a stored
/// layer feeds `layers` (volumes' chains and images, points taken and
/// machines' regions, points, points taken and what is carried), so a layer
/// no row counts is referred to by none.
impl Derived {
    /// Whether some row refers to `layer`.
    pub(crate) fn referenced(&self, layer: &proto::StoredLayerName) -> bool {
        LayerRef::of(layer).is_some_and(|layer| self.layers.holds(&layer))
    }

    /// The stored layers rows refer to, counted, and what of them the
    /// collection changes.
    pub(crate) fn layers(&self) -> &LayerUse {
        &self.layers
    }
}
