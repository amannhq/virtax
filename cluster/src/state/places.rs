//! The pool's places as a node holds them: the state's list of places,
//! each known by its position, with where each place is first listed beside
//! it, so that "the place listed at" is found without a walk. A place
//! listed twice keeps both positions; the first listed is the one that
//! counts.

use std::collections::BTreeMap;
use std::sync::Arc;

use rpds::RedBlackTreeMapSync;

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
        derived.pool_taken.moved(
            gone.map(|(on, at, _)| (on, at)),
            made.map(|(on, at, _)| (on, at)),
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

/// Where each place is first listed: in a grid of slots for a place at a
/// multiple of 64 MiB listed first at a position that fits a slot, and in a
/// map for every other. Only the size depends on how many lie on the grid.
#[derive(Clone, Default)]
pub struct Firsts {
    grid: RedBlackTreeMapSync<String, RedBlackTreeMapSync<u64, Arc<[u32; SLOTS]>>>,
    off: RedBlackTreeMapSync<String, RedBlackTreeMapSync<u64, u64>>,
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

/// Where each place is first listed, gathered in plain maps while a whole
/// list is read and made shared once at its end.
#[derive(Default)]
pub struct Gathering {
    grid: BTreeMap<String, BTreeMap<u64, Box<[u32; SLOTS]>>>,
    off: BTreeMap<String, BTreeMap<u64, u64>>,
}

impl Gathering {
    fn note(&mut self, on: &str, at: u64, position: u64) {
        let stored = position
            .checked_add(1)
            .and_then(|stored| u32::try_from(stored).ok());
        if let Some((chunk, within)) = slot(at)
            && let Some(slots) = self.grid.get(on).and_then(|chunks| chunks.get(&chunk))
            && slots[within] != 0
        {
            return;
        }
        if self
            .off
            .get(on)
            .is_some_and(|places| places.contains_key(&at))
        {
            return;
        }
        match (slot(at), stored) {
            (Some((chunk, within)), Some(stored)) => {
                let chunks = match self.grid.get_mut(on) {
                    Some(chunks) => chunks,
                    None => self.grid.entry(String::from(on)).or_default(),
                };
                chunks.entry(chunk).or_insert_with(|| Box::new([0; SLOTS]))[within] = stored;
            }
            (None, _) | (_, None) => {
                let places = match self.off.get_mut(on) {
                    Some(places) => places,
                    None => self.off.entry(String::from(on)).or_default(),
                };
                places.insert(at, position);
            }
        }
    }

    fn shared(self) -> Firsts {
        let mut firsts = Firsts::default();
        for (on, chunks) in self.grid {
            let mut held = RedBlackTreeMapSync::new_sync();
            for (chunk, slots) in chunks {
                held.insert_mut(chunk, Arc::from(slots));
            }
            firsts.grid.insert_mut(on, held);
        }
        for (on, places) in self.off {
            let mut held = RedBlackTreeMapSync::new_sync();
            for (at, position) in places {
                held.insert_mut(at, position);
            }
            firsts.off.insert_mut(on, held);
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
    /// The first place listed at `at` of `on`, with its position.
    pub fn first(&self, on: &str, at: u64) -> Option<(u64, &proto::Segment)> {
        let position = self.beside().first(on, at)?;
        self.get(position).map(|row| (position, row))
    }
}

#[cfg(test)]
mod tests;
