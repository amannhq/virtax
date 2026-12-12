//! The one way to the pool's places: every read and write of the state's
//! segments outside this module goes through the calls here.
//!
//! The order of the places is part of the agreed state, and so of every
//! state encoded: a place is listed where it was first named (a grant or a
//! whole that names a place not listed yet lists it last), it never moves
//! and is never taken out, and only its use (held, sealed or free) changes.
//! Every list these calls give is in that order, its position order; none
//! comes from the order of a map.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::{layer_of, proto};
use crate::state::places::{ByHolder, ByLayer, LayerKey, PlaceUse};
use crate::state::{Places, State};
use proto::segment::{Held, Use};

/// The pool's places as a state lists them.
#[derive(Clone, Copy)]
pub struct Segments<'a> {
    places: &'a Places,
}

/// How many places of a pool volume are held and sealed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub held: u64,
    pub sealed: u64,
}

impl<'a> Segments<'a> {
    pub(crate) fn of(places: &'a Places) -> Self {
        Self { places }
    }

    /// How many places are listed.
    pub fn len(self) -> u64 {
        self.places.listed()
    }

    pub fn is_empty(self) -> bool {
        self.places.listed() == 0
    }

    /// Every place listed, in position order: a walk of every place.
    pub fn iter(self) -> impl Iterator<Item = &'a proto::Segment> + use<'a> {
        self.places.rows()
    }

    /// The places held or sealed for `layer`, with their positions, in
    /// position order.
    pub fn on_layer(
        self,
        layer: &proto::StoredLayerName,
    ) -> impl Iterator<Item = (u64, &'a proto::Segment)> + use<'a> {
        self.places.on::<ByLayer>(&LayerKey::of(layer))
    }

    /// The places `by` holds for `layer` (or for no layer), with their
    /// positions, in position order.
    pub fn held_by_any(
        self,
        by: &str,
        layer: Option<&proto::StoredLayerName>,
    ) -> impl Iterator<Item = (u64, &'a proto::Segment)> + use<'a> {
        self.places
            .on::<ByHolder>(&(String::from(by), layer.map(LayerKey::of)))
    }

    /// Every place `by` holds, for any layer or none, with its position, in
    /// the order of the layers and then of the positions.
    pub fn held_by_holder(
        self,
        by: &str,
    ) -> impl Iterator<Item = (u64, &'a proto::Segment)> + use<'a> {
        let holder = String::from(by);
        self.places
            .within::<ByHolder>((String::from(by), None)..)
            .take_while(move |(_, segment)| {
                matches!(&segment.r#use, Some(Use::Held(held)) if held.by == holder)
            })
    }

    /// Every layer some place is held or sealed for, in the index's order:
    /// a walk of the layers, not of the places.
    pub fn layers(self) -> impl Iterator<Item = &'a LayerKey> + use<'a> {
        self.places.values::<ByLayer>()
    }

    /// The places held or sealed for the layer `layer` names, with their
    /// positions, in position order.
    pub fn on_key(
        self,
        layer: &LayerKey,
    ) -> impl Iterator<Item = (u64, &'a proto::Segment)> + use<'a> {
        self.places.on::<ByLayer>(layer)
    }

    /// The places as they are held, for the tests that hold their indexes
    /// against a scan.
    #[cfg(test)]
    pub(crate) fn held(self) -> &'a Places {
        self.places
    }

    /// Every place listed with its position, in position order: a walk of
    /// every place.
    pub fn positioned(self) -> impl Iterator<Item = (u64, &'a proto::Segment)> + use<'a> {
        self.places.positioned()
    }

    /// The place at `position`.
    pub fn get(self, position: u64) -> Option<&'a proto::Segment> {
        self.places.get(position)
    }

    /// The first place listed at `at` of pool volume `on`, with its
    /// position.
    pub fn at(self, on: &str, at: u64) -> Option<(u64, &'a proto::Segment)> {
        self.places.first(on, at)
    }

    /// Whether any place is held or sealed for `layer`.
    pub fn has_layer(self, layer: &proto::StoredLayerName) -> bool {
        self.places.count::<ByLayer>(&LayerKey::of(layer)) > 0
    }

    /// How many places are held or sealed for `layer`.
    pub fn count_of(self, layer: &proto::StoredLayerName) -> usize {
        let count = self.places.count::<ByLayer>(&LayerKey::of(layer));
        usize::try_from(count).unwrap_or(usize::MAX)
    }

    /// For each of `layers`, how many places are held or sealed for it: a
    /// table to look in, never to list.
    pub fn count_each(
        self,
        layers: &HashSet<proto::StoredLayerName>,
    ) -> std::collections::HashMap<&'a proto::StoredLayerName, u32> {
        let mut counts = std::collections::HashMap::new();
        for layer in layers {
            let key = LayerKey::of(layer);
            let count = self.places.count::<ByLayer>(&key);
            let named = self
                .places
                .on::<ByLayer>(&key)
                .find_map(|(_, segment)| layer_of(segment));
            if let Some(named) = named {
                counts.insert(named, u32::try_from(count).unwrap_or(u32::MAX));
            }
        }
        counts
    }

    /// The places held for `layer`, by any worker, in position order.
    pub fn held_for(
        self,
        layer: &proto::StoredLayerName,
    ) -> impl Iterator<Item = (&'a proto::Segment, &'a Held)> + use<'a> {
        self.places
            .on::<ByLayer>(&LayerKey::of(layer))
            .filter_map(|(_, segment)| match &segment.r#use {
                Some(Use::Held(held)) => Some((segment, held)),
                _ => None,
            })
    }

    /// Whether any worker holds a place for `layer`.
    pub fn is_held(self, layer: &proto::StoredLayerName) -> bool {
        self.held_for(layer).next().is_some()
    }

    /// The places `by` holds for `layer`, in position order.
    pub fn held_by(
        self,
        by: &str,
        layer: &proto::StoredLayerName,
    ) -> impl Iterator<Item = &'a proto::Segment> + use<'a> {
        self.places
            .on::<ByHolder>(&(String::from(by), Some(LayerKey::of(layer))))
            .map(|(_, segment)| segment)
    }

    /// Whether `by` holds the place at `at` of `on` for `layer`.
    pub fn holds(
        self,
        on: &str,
        at: u64,
        by: &str,
        layer: Option<&proto::StoredLayerName>,
    ) -> bool {
        self.places
            .on::<ByHolder>(&(String::from(by), layer.map(LayerKey::of)))
            .any(|(_, segment)| segment.on == on && segment.at == at)
    }

    /// How many of the places of pool volume `on` from `from` up to `to` are
    /// held or sealed, each place listed counted: the places of that
    /// stretch alone are read, unless a place is listed twice.
    pub fn used_in(self, on: &str, from: u64, to: u64) -> usize {
        if let Some(stretch) = self.places.stretch(on, from, to) {
            return stretch
                .into_iter()
                .filter(|(_, segment)| matches!(segment.r#use, Some(Use::Held(_) | Use::Sealed(_))))
                .count();
        }
        self.places
            .rows()
            .filter(|segment| {
                segment.on == on
                    && (from..to).contains(&segment.at)
                    && matches!(segment.r#use, Some(Use::Held(_) | Use::Sealed(_)))
            })
            .count()
    }

    /// Every place held or sealed, as (pool volume, at), in position order.
    pub fn taken(self) -> impl Iterator<Item = (&'a str, u64)> + 'a {
        self.places
            .rows()
            .filter(|segment| matches!(segment.r#use, Some(Use::Held(_) | Use::Sealed(_))))
            .map(|segment| (segment.on.as_str(), segment.at))
    }

    /// Every place of pool volume `on` held or sealed, by where it lies, in
    /// that order: the volume's places alone are read, unless a place is
    /// listed twice, when every place is read and each listing counts.
    pub fn taken_on(self, on: &str) -> Vec<u64> {
        let taken =
            |segment: &proto::Segment| matches!(segment.r#use, Some(Use::Held(_) | Use::Sealed(_)));
        match self.places.stretch(on, 0, u64::MAX) {
            Some(stretch) => stretch
                .into_iter()
                .filter(|(_, segment)| taken(segment))
                .map(|(_, segment)| segment.at)
                .collect(),
            None => {
                let mut ats: Vec<u64> = self
                    .places
                    .rows()
                    .filter(|segment| segment.on == on && taken(segment))
                    .map(|segment| segment.at)
                    .collect();
                ats.sort_unstable();
                ats
            }
        }
    }

    /// The pool volumes some place is listed on, by name: a walk of every
    /// place; [`State::place_volumes`] reads them off the counts.
    pub fn volumes(self) -> BTreeSet<&'a str> {
        self.places
            .rows()
            .map(|segment| segment.on.as_str())
            .collect()
    }

    /// For each pool volume a place is listed on, by name, how many of its
    /// places are held and sealed.
    pub fn counts(self) -> BTreeMap<&'a str, Counts> {
        let mut counts: BTreeMap<&'a str, Counts> = BTreeMap::new();
        for segment in self.places.rows() {
            let counted = counts.entry(segment.on.as_str()).or_default();
            match segment.r#use {
                Some(Use::Held(_)) => counted.held += 1,
                Some(Use::Sealed(_)) => counted.sealed += 1,
                Some(Use::Free(_)) | None => {}
            }
        }
        counts
    }
}

/// What is counted of the pool's places as they are written: read without
/// a walk of the places.
impl State {
    /// For each pool volume a place is listed on, by name, how many of its
    /// places are held and sealed, each listing counted.
    pub fn place_counts(&self) -> BTreeMap<&str, Counts> {
        let mut counts: BTreeMap<&str, Counts> = BTreeMap::new();
        for (on, used, count) in self.derived().places() {
            let counted = counts.entry(on).or_default();
            match used {
                PlaceUse::Held => counted.held += count,
                PlaceUse::Sealed => counted.sealed += count,
                PlaceUse::Free => {}
            }
        }
        counts
    }

    /// The pool volumes some place is listed on, by name.
    pub fn place_volumes(&self) -> BTreeSet<&str> {
        self.derived().places().map(|(on, _, _)| on).collect()
    }
}

/// Every write of the pool's places, each through the state, which notes
/// it touched: a write finds the positions it changes, each judged by its
/// own place alone, and then gives each its new use.
impl State {
    /// Gives the place at `at` of `on` the use `held`: the first place listed
    /// there, or a new place listed last when none is.
    pub(crate) fn hold(&mut self, on: &str, at: u64, held: &Use) {
        match self.segments().at(on, at) {
            Some((position, _)) => self.use_place(position, Some(held.clone())),
            None => {
                self.list_place(proto::Segment {
                    on: String::from(on),
                    at,
                    r#use: Some(held.clone()),
                });
            }
        }
    }

    /// Seals for `layer` every place held for it.
    pub(crate) fn seal_layer(&mut self, layer: &proto::StoredLayerName) {
        let held: Vec<u64> = self
            .segments()
            .on_layer(layer)
            .filter(|(_, segment)| matches!(&segment.r#use, Some(Use::Held(_))))
            .map(|(position, _)| position)
            .collect();
        self.use_places(held.into_iter().map(|position| (position, sealed(layer))));
    }

    /// Seals for `layer` the first place listed at `at` of `on`, or a new
    /// place listed last when none is.
    pub(crate) fn seal_at(&mut self, on: &str, at: u64, layer: &proto::StoredLayerName) {
        match self.segments().at(on, at) {
            Some((position, _)) => self.use_place(position, sealed(layer)),
            None => {
                self.list_place(proto::Segment {
                    on: String::from(on),
                    at,
                    r#use: sealed(layer),
                });
            }
        }
    }

    /// Of the places held for `layer`: those `named` are sealed for it, and
    /// `by`'s others are free again.
    pub(crate) fn seal_named(
        &mut self,
        layer: &proto::StoredLayerName,
        named: &BTreeSet<(String, u64)>,
        by: &str,
    ) {
        let changed: Vec<(u64, Option<Use>)> = self
            .segments()
            .on_layer(layer)
            .filter_map(|(position, segment)| {
                let Some(Use::Held(held)) = &segment.r#use else {
                    return None;
                };
                if held.layer.as_ref() != Some(layer) {
                    return None;
                }
                if named.contains(&(segment.on.clone(), segment.at)) {
                    Some((position, sealed(layer)))
                } else if held.by == by {
                    Some((position, free()))
                } else {
                    None
                }
            })
            .collect();
        self.use_places(changed);
    }

    /// Frees the places sealed for `layer`, and with `held_too` those held
    /// for it as well.
    pub(crate) fn free_layer(&mut self, layer: &proto::StoredLayerName, held_too: bool) {
        let freed: Vec<u64> = self
            .segments()
            .on_layer(layer)
            .filter(|(_, segment)| match &segment.r#use {
                Some(Use::Sealed(sealed)) => sealed.layer.as_ref() == Some(layer),
                Some(Use::Held(held)) => held_too && held.layer.as_ref() == Some(layer),
                Some(Use::Free(_)) | None => false,
            })
            .map(|(position, _)| position)
            .collect();
        self.use_places(freed.into_iter().map(|position| (position, free())));
    }

    /// Frees each place at `places` that `by` holds for `layer`.
    pub(crate) fn give_back(
        &mut self,
        by: &str,
        layer: Option<&proto::StoredLayerName>,
        places: &[proto::SegmentAt],
    ) {
        let named: HashSet<(&str, u64)> = places
            .iter()
            .map(|named| (named.on.as_str(), named.at))
            .collect();
        let freed: Vec<u64> = self
            .segments()
            .held_by_any(by, layer)
            .filter(|(_, segment)| {
                named.contains(&(segment.on.as_str(), segment.at))
                    && matches!(
                        &segment.r#use,
                        Some(Use::Held(held)) if held.by == by && held.layer.as_ref() == layer
                    )
            })
            .map(|(position, _)| position)
            .collect();
        self.use_places(freed.into_iter().map(|position| (position, free())));
    }

    /// Hands the places `from` holds for any of `layers` to `to`.
    pub(crate) fn hand_over(
        &mut self,
        from: &str,
        to: &str,
        layers: &HashSet<proto::StoredLayerName>,
    ) {
        let places = self.segments();
        let handed: Vec<(u64, Use)> = layers
            .iter()
            .flat_map(|layer| places.held_by_any(from, Some(layer)))
            .filter_map(|(position, segment)| match &segment.r#use {
                Some(Use::Held(held))
                    if held.by == from
                        && held
                            .layer
                            .as_ref()
                            .is_some_and(|layer| layers.contains(layer)) =>
                {
                    Some((
                        position,
                        Use::Held(Held {
                            by: String::from(to),
                            ..held.clone()
                        }),
                    ))
                }
                _ => None,
            })
            .collect();
        self.use_places(
            handed
                .into_iter()
                .map(|(position, r#use)| (position, Some(r#use))),
        );
    }
}

pub(super) fn sealed(layer: &proto::StoredLayerName) -> Option<Use> {
    Some(Use::Sealed(proto::segment::Sealed {
        layer: Some(layer.clone()),
    }))
}

pub(super) fn free() -> Option<Use> {
    Some(Use::Free(proto::segment::Free {}))
}
