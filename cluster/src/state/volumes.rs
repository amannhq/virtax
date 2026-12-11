//! The volumes and the stored layers: what the pool keeps of each disk and
//! of each layer it holds places for.

use super::derived::{Derived, LayerRef};
use super::kinds::Feeds;
use super::table::{Field, Kind, NoIndexes};
use crate::proto;
use proto::stored_layer_name::Name;

/// The volumes, one per disk, by the disk's id: made only with their disk,
/// and taken out only with it.
pub struct Volumes;

crate::index!(
    /// The volumes whose chain has a layer: one entry for each layer of the
    /// chain.
    pub VolumeByLayer on Volumes: String = |volume| volume.chain.iter().map(|layer| layer.layer.clone())
);
crate::index!(
    /// The volumes a worker still holds.
    pub VolumeByHolder on Volumes: String = |volume| volume.held.clone()
);
crate::indexes!(pub VolumeIndexes for Volumes { VolumeByLayer, VolumeByHolder });

impl Field for Volumes {
    const FIELD: &'static str = "volumes";
    type Key = String;
    type Row = proto::Volume;
}

impl Kind for Volumes {
    type Indexes = VolumeIndexes;

    fn key(row: &proto::Volume) -> String {
        row.name.clone()
    }
}

/// A volume refers to the disk layers of its chain, once for each time the
/// chain names one.
impl Feeds for Volumes {
    fn feed(derived: &mut Derived, before: Option<&Self::Row>, after: Option<&Self::Row>) {
        let (gone, made) = chain_moved(before, after);
        derived.layers.moved(
            gone.into_iter()
                .map(|layer| LayerRef::Disk(String::from(layer))),
            made.into_iter()
                .map(|layer| LayerRef::Disk(String::from(layer))),
        );
    }
}

/// The layers a volume's chain names `before` and not `after`, and `after`
/// and not `before`, each as many times more as it is named more: a write
/// moves only what its chain changed into the count, and a freeze moves one
/// layer, however long the chain.
fn chain_moved<'v>(
    before: Option<&'v proto::Volume>,
    after: Option<&'v proto::Volume>,
) -> (Vec<&'v str>, Vec<&'v str>) {
    let mut by: std::collections::BTreeMap<&str, i64> = std::collections::BTreeMap::new();
    for layer in before.into_iter().flat_map(|volume| volume.chain.iter()) {
        *by.entry(layer.layer.as_str()).or_default() -= 1;
    }
    for layer in after.into_iter().flat_map(|volume| volume.chain.iter()) {
        *by.entry(layer.layer.as_str()).or_default() += 1;
    }
    let mut gone = Vec::new();
    let mut made = Vec::new();
    for (layer, moved) in by {
        let times = usize::try_from(moved.unsigned_abs()).unwrap_or(usize::MAX);
        match moved {
            ..0 => gone.extend(std::iter::repeat_n(layer, times)),
            1.. => made.extend(std::iter::repeat_n(layer, times)),
            0 => {}
        }
    }
    (gone, made)
}

/// A stored layer is what is referred to, and refers to nothing: it feeds
/// which stored layers there are, for the collection's unkept layers.
impl Feeds for Layers {
    fn feed(derived: &mut Derived, before: Option<&Self::Row>, after: Option<&Self::Row>) {
        derived.layers.stored_moved(before, after);
    }
}

/// A stored layer's name as the layers table keys it: every name a row can
/// hold, the absent one and the one that names no kind included, so that
/// what a state holds today is taken in as it is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayerKey {
    Absent,
    Unnamed,
    Disk(String),
    Memory(String),
    State(String),
}

impl LayerKey {
    pub fn of(name: Option<&proto::StoredLayerName>) -> Self {
        match name.map(|name| name.name.as_ref()) {
            None => Self::Absent,
            Some(None) => Self::Unnamed,
            Some(Some(Name::Disk(name))) => Self::Disk(name.clone()),
            Some(Some(Name::Memory(name))) => Self::Memory(name.clone()),
            Some(Some(Name::State(point))) => Self::State(point.clone()),
        }
    }

    pub fn named(name: &proto::StoredLayerName) -> Self {
        Self::of(Some(name))
    }
}

/// The stored layers: a disk's or a memory layer, found or made by name
/// (`apply::stored`), and taken out by the pool's collection.
pub struct Layers;

impl Field for Layers {
    const FIELD: &'static str = "layers";
    type Key = LayerKey;
    type Row = proto::StoredLayer;
}

impl Kind for Layers {
    type Indexes = NoIndexes;

    fn key(row: &proto::StoredLayer) -> LayerKey {
        LayerKey::of(row.layer.as_ref())
    }
}
