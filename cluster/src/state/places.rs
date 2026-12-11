//! The pool's places as a node holds them: the state's list of places,
//! each known by its position, with where each place is first listed beside
//! it, so that "the place listed at" is found without a walk. A place
//! listed twice keeps both positions; the first listed is the one that
//! counts.

use std::collections::BTreeMap;
use std::sync::Arc;

use rpds::{RedBlackTreeMapSync, RedBlackTreeSetSync};

use super::derived::{Derived, Taken};
use super::kinds::Feeds;
use super::listed::{Beside, Listed, Listing};
use super::table::Field;
use crate::proto;
use crate::proto::segment::Use;

/// The pool's places, as the agreed state lists them, each known by its
/// position.
pub struct PoolPlaces;

impl Field for PoolPlaces {
    const FIELD: &'static str = "segments";
    type Key = u64;
    type Row = proto::Segment;
}

/// Each place feeds the pool's figures: its volume, and where it is held
/// or sealed its use and where it lies.
impl Feeds for PoolPlaces {
    fn feed(derived: &mut Derived, before: Option<&Self::Row>, after: Option<&Self::Row>) {
        let volume = |place: &proto::Segment| place.on.clone();
        let taken = |place: &proto::Segment| match place.r#use {
            Some(Use::Held(_)) => Some(Taken::Held),
            Some(Use::Sealed(_)) => Some(Taken::Sealed),
            Some(Use::Free(_)) | None => None,
        };
        derived
            .pool_volumes
            .moved(before.map(volume), after.map(volume));
        let used = |place: Option<&proto::Segment>| {
            place.and_then(|place| taken(place).map(|taken| (place.on.clone(), place.at, taken)))
        };
        let (gone, made) = (used(before), used(after));
        derived.pool_uses.moved(
            gone.clone().map(|(on, _, taken)| (on, taken)),
            made.clone().map(|(on, _, taken)| (on, taken)),
        );
        derived.pool_chunks.moved(
            gone.map(|(on, at, _)| (on, at / CHUNK)),
            made.map(|(on, at, _)| (on, at / CHUNK)),
        );
    }
}

impl Listing for PoolPlaces {
    type Beside = Firsts;
    type Indexes = PlaceIndexes;
}

/// A layer a place is held or sealed for, ordered so that an index can find
/// its places: the name of a disk, memory or state layer, or a layer named
/// without a name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum LayerKey {
    Unnamed,
    Disk(String),
    Memory(String),
    State(String),
}

impl LayerKey {
    pub fn of(layer: &proto::StoredLayerName) -> Self {
        use proto::stored_layer_name::Name;
        match &layer.name {
            None => Self::Unnamed,
            Some(Name::Disk(name)) => Self::Disk(name.clone()),
            Some(Name::Memory(name)) => Self::Memory(name.clone()),
            Some(Name::State(point)) => Self::State(point.clone()),
        }
    }
}

/// The layer a place is held or sealed for; none for a free place, or one
/// held or sealed for no layer.
fn layer_of(place: &proto::Segment) -> Option<&proto::StoredLayerName> {
    match place.r#use.as_ref()? {
        Use::Held(held) => held.layer.as_ref(),
        Use::Sealed(sealed) => sealed.layer.as_ref(),
        Use::Free(_) => None,
    }
}

crate::index!(
    /// The places held or sealed for each layer.
    pub ByLayer on PoolPlaces: LayerKey = |place| layer_of(place).map(LayerKey::of)
);
crate::index!(
    /// The places each worker holds, by worker and the layer it holds them
    /// for, if it names one.
    pub ByHolder on PoolPlaces: (String, Option<LayerKey>) = |place| match &place.r#use {
        Some(Use::Held(held)) => Some((held.by.clone(), held.layer.as_ref().map(LayerKey::of))),
        _ => None,
    }
);
crate::indexes!(
    /// The pool's places' indexes: only places held or sealed are in them.
    pub PlaceIndexes for PoolPlaces { ByLayer, ByHolder }
);

/// The pool's places as a node holds them.
pub type Places = Listed<PoolPlaces>;

/// Places on a pool volume's grid of 64 MiB lie at a multiple of it; their
/// first positions are held in slots of a chunk, the rest in a map.
const GRID: u64 = 64 << 20;
const SLOTS: usize = 1024;

/// How much of a pool volume one chunk of the grid's slots covers: the
/// places in it are counted by their use, so that how many are taken in a
/// stretch is the sum of the chunks it covers and the places at its edges.
pub const CHUNK: u64 = GRID * SLOTS as u64;

/// Where each place is first listed: in a grid of slots for a place at a
/// multiple of 64 MiB listed first at a position that fits a slot, and in a
/// map for every other. Only the size depends on how many lie on the grid.
#[derive(Clone, Default)]
pub struct Firsts {
    grid: RedBlackTreeMapSync<String, RedBlackTreeMapSync<u64, Arc<[u32; SLOTS]>>>,
    off: RedBlackTreeMapSync<String, RedBlackTreeMapSync<u64, u64>>,
    /// Every later position of a place listed again: (volume, at, position).
    again: RedBlackTreeSetSync<(String, u64, u64)>,
}

/// The chunk of a place on the grid and its slot in it.
fn slot(at: u64) -> Option<(u64, usize)> {
    if !at.is_multiple_of(GRID) {
        return None;
    }
    let slot = at / GRID;
    let within = usize::try_from(slot % SLOTS as u64).ok()?;
    Some((slot / SLOTS as u64, within))
}

impl Firsts {
    fn first(&self, on: &str, at: u64) -> Option<u64> {
        let gridded = slot(at).and_then(|(chunk, within)| {
            let stored = self.grid.get(on)?.get(&chunk)?[within];
            stored.checked_sub(1).map(u64::from)
        });
        gridded.or_else(|| self.off.get(on)?.get(&at).copied())
    }

    /// Notes `position` as where the place at `at` of `on` is listed, unless
    /// it is listed before.
    fn note(&mut self, on: &str, at: u64, position: u64) {
        if self.first(on, at).is_some() {
            self.again.insert_mut((String::from(on), at, position));
            return;
        }
        let stored = position
            .checked_add(1)
            .and_then(|stored| u32::try_from(stored).ok());
        match (slot(at), stored) {
            (Some((chunk, within)), Some(stored)) => {
                if self.grid.get(on).is_none() {
                    self.grid
                        .insert_mut(String::from(on), RedBlackTreeMapSync::new_sync());
                }
                let Some(chunks) = self.grid.get_mut(on) else {
                    return;
                };
                if chunks.get(&chunk).is_none() {
                    chunks.insert_mut(chunk, Arc::new([0; SLOTS]));
                }
                if let Some(slots) = chunks.get_mut(&chunk) {
                    Arc::make_mut(slots)[within] = stored;
                }
            }
            (None, _) | (_, None) => {
                if self.off.get(on).is_none() {
                    self.off
                        .insert_mut(String::from(on), RedBlackTreeMapSync::new_sync());
                }
                if let Some(places) = self.off.get_mut(on) {
                    places.insert_mut(at, position);
                }
            }
        }
    }
}

impl Firsts {
    /// The positions of every place listed on `on` from `from` up to `to`,
    /// each listing once, in no set order: the slots of the grid in that
    /// range read, so a range within a chunk or two reads at most their
    /// slots.
    fn listed_in(&self, on: &str, from: u64, to: u64) -> Vec<u64> {
        let mut positions = Vec::new();
        if from >= to {
            return positions;
        }
        if let Some(chunks) = self.grid.get(on) {
            for (chunk, slots) in chunks.range(from / CHUNK..=(to - 1) / CHUNK) {
                for (within, stored) in (0..).zip(slots.iter()) {
                    let at = chunk
                        .checked_mul(SLOTS as u64)
                        .and_then(|first| first.checked_add(within))
                        .and_then(|slot| slot.checked_mul(GRID));
                    if let (Some(at), Some(position)) = (at, stored.checked_sub(1))
                        && (from..to).contains(&at)
                    {
                        positions.push(u64::from(position));
                    }
                }
            }
        }
        if let Some(places) = self.off.get(on) {
            positions.extend(places.range(from..to).map(|(_, position)| *position));
        }
        positions.extend(
            self.again
                .range((String::from(on), from, 0)..(String::from(on), to, 0))
                .map(|(_, _, position)| *position),
        );
        positions
    }
}

/// Where each place is first listed, gathered in plain maps while a whole
/// list is read and made shared once at its end: the volumes numbered as
/// they are first seen and the last one remembered, and the chunk of slots
/// being filled kept at hand, so that a row costs no lookup by a volume's
/// name nor, while rows stay in one chunk, by its chunk.
#[derive(Default)]
pub struct Gathering {
    volumes: Vec<(String, Volume)>,
    last: usize,
    again: Vec<(String, u64, u64)>,
}

/// One volume's first positions while a whole list is read.
#[derive(Default)]
struct Volume {
    grid: BTreeMap<u64, Box<[u32; SLOTS]>>,
    filling: Option<(u64, Box<[u32; SLOTS]>)>,
    off: BTreeMap<u64, u64>,
}

impl Volume {
    /// The slots of `chunk`, made the chunk being filled.
    fn slots(&mut self, chunk: u64) -> &mut [u32; SLOTS] {
        let filling = match self.filling.take() {
            Some((filled, slots)) if filled == chunk => (filled, slots),
            Some((filled, slots)) => {
                self.grid.insert(filled, slots);
                let slots = self
                    .grid
                    .remove(&chunk)
                    .unwrap_or_else(|| Box::new([0; SLOTS]));
                (chunk, slots)
            }
            None => {
                let slots = self
                    .grid
                    .remove(&chunk)
                    .unwrap_or_else(|| Box::new([0; SLOTS]));
                (chunk, slots)
            }
        };
        &mut self.filling.insert(filling).1
    }

    /// Notes `position` as where the place at `at` is first listed, and
    /// answers whether it is listed before.
    fn note(&mut self, at: u64, position: u64) -> bool {
        let stored = position
            .checked_add(1)
            .and_then(|stored| u32::try_from(stored).ok());
        if self.off.contains_key(&at) {
            return true;
        }
        match (slot(at), stored) {
            (Some((chunk, within)), Some(stored)) => {
                let slot = &mut self.slots(chunk)[within];
                if *slot != 0 {
                    return true;
                }
                *slot = stored;
            }
            (Some((chunk, within)), None) => {
                if self.slots(chunk)[within] != 0 {
                    return true;
                }
                self.off.insert(at, position);
            }
            (None, _) => {
                self.off.insert(at, position);
            }
        }
        false
    }

    fn shared(
        mut self,
    ) -> (
        RedBlackTreeMapSync<u64, Arc<[u32; SLOTS]>>,
        RedBlackTreeMapSync<u64, u64>,
    ) {
        if let Some((chunk, slots)) = self.filling.take() {
            self.grid.insert(chunk, slots);
        }
        let mut grid = RedBlackTreeMapSync::new_sync();
        for (chunk, slots) in self.grid {
            grid.insert_mut(chunk, Arc::from(slots));
        }
        let mut off = RedBlackTreeMapSync::new_sync();
        for (at, position) in self.off {
            off.insert_mut(at, position);
        }
        (grid, off)
    }
}

impl Gathering {
    fn note(&mut self, on: &str, at: u64, position: u64) {
        let known = self
            .volumes
            .get(self.last)
            .is_some_and(|(name, _)| name == on);
        if !known {
            self.last = match self.volumes.iter().position(|(name, _)| name == on) {
                Some(at) => at,
                None => {
                    self.volumes.push((String::from(on), Volume::default()));
                    self.volumes.len() - 1
                }
            };
        }
        if let Some((_, volume)) = self.volumes.get_mut(self.last)
            && volume.note(at, position)
        {
            self.again.push((String::from(on), at, position));
        }
    }

    fn shared(self) -> Firsts {
        let mut firsts = Firsts::default();
        for (on, volume) in self.volumes {
            let (grid, off) = volume.shared();
            if !grid.is_empty() {
                firsts.grid.insert_mut(on.clone(), grid);
            }
            if !off.is_empty() {
                firsts.off.insert_mut(on, off);
            }
        }
        for listed in self.again {
            firsts.again.insert_mut(listed);
        }
        firsts
    }
}

impl Beside<proto::Segment> for Firsts {
    type Gathering = Gathering;

    fn gather(gathering: &mut Gathering, row: &proto::Segment, position: u64) {
        gathering.note(&row.on, row.at, position);
    }

    fn gathered(gathering: Gathering) -> Self {
        gathering.shared()
    }

    fn listed(&mut self, row: &proto::Segment, position: u64) {
        self.note(&row.on, row.at, position);
    }
}

impl Listed<PoolPlaces> {
    /// Every place listed on `on` from `from` up to `to`, each listing once,
    /// with its position, in no set order.
    pub fn listed_in(
        &self,
        on: &str,
        from: u64,
        to: u64,
    ) -> impl Iterator<Item = (u64, &proto::Segment)> {
        self.beside()
            .listed_in(on, from, to)
            .into_iter()
            .filter_map(|position| self.get(position).map(|place| (position, place)))
    }

    /// The first place listed at `at` of `on`, with its position.
    pub fn first(&self, on: &str, at: u64) -> Option<(u64, &proto::Segment)> {
        let position = self.beside().first(on, at)?;
        self.get(position).map(|row| (position, row))
    }
}

#[cfg(test)]
mod tests;
