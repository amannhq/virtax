//! The one way to the pool's places: every read and write of the state's
//! segments outside this module goes through the calls here.
//!
//! The order of the places is part of the agreed state, and so of every
//! state encoded: a place is listed where it was first named (a grant or a
//! whole that names a place not listed yet appends it), it never moves and
//! is never taken out, and only its use (held, sealed or free) changes.
//! Every list these calls give is in that order, its position order; none
//! comes from the order of a map.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::{layer_of, proto};
use crate::state::State;
use proto::segment::{Held, Use};

/// The pool's places as a state lists them.
#[derive(Clone, Copy)]
pub struct Segments<'a> {
    all: &'a [proto::Segment],
}

/// How many places of a pool volume are held and sealed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub held: u64,
    pub sealed: u64,
}

impl<'a> Segments<'a> {
    pub(crate) fn of(state: &'a proto::State) -> Self {
        Self {
            all: &state.segments,
        }
    }

    /// How many places are listed.
    pub fn len(self) -> usize {
        self.all.len()
    }

    pub fn is_empty(self) -> bool {
        self.all.is_empty()
    }

    /// Every place listed, in position order.
    pub fn iter(
        self,
    ) -> impl DoubleEndedIterator<Item = &'a proto::Segment> + ExactSizeIterator + use<'a> {
        self.all.iter()
    }

    /// The place at `position`.
    pub fn get(self, position: usize) -> Option<&'a proto::Segment> {
        self.all.get(position)
    }

    /// The first place listed at `at` of pool volume `on`, with its
    /// position.
    pub fn at(self, on: &str, at: u64) -> Option<(usize, &'a proto::Segment)> {
        self.all
            .iter()
            .enumerate()
            .find(|(_, segment)| segment.on == on && segment.at == at)
    }

    /// The places held or sealed for `layer`, in position order.
    pub fn of_layer(
        self,
        layer: &proto::StoredLayerName,
    ) -> impl Iterator<Item = &'a proto::Segment> + use<'a> {
        let layer = layer.clone();
        self.all
            .iter()
            .filter(move |segment| layer_of(segment) == Some(&layer))
    }

    /// Whether any place is held or sealed for `layer`.
    pub fn has_layer(self, layer: &proto::StoredLayerName) -> bool {
        self.all
            .iter()
            .any(|segment| layer_of(segment) == Some(layer))
    }

    /// How many places are held or sealed for `layer`.
    pub fn count_of(self, layer: &proto::StoredLayerName) -> usize {
        self.all
            .iter()
            .filter(|segment| layer_of(segment) == Some(layer))
            .count()
    }

    /// For each of `layers`, how many places are held or sealed for it: a
    /// table to look in, never to list.
    pub fn count_each(
        self,
        layers: &HashSet<proto::StoredLayerName>,
    ) -> std::collections::HashMap<&'a proto::StoredLayerName, u32> {
        let mut counts = std::collections::HashMap::new();
        for layer in self.all.iter().filter_map(layer_of) {
            if layers.contains(layer) {
                *counts.entry(layer).or_default() += 1;
            }
        }
        counts
    }

    /// The places held for `layer`, by any worker, in position order.
    pub fn held_for(
        self,
        layer: &proto::StoredLayerName,
    ) -> impl Iterator<Item = (&'a proto::Segment, &'a Held)> + use<'a> {
        let layer = layer.clone();
        self.all
            .iter()
            .filter_map(move |segment| match &segment.r#use {
                Some(Use::Held(held)) if held.layer.as_ref() == Some(&layer) => {
                    Some((segment, held))
                }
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
        let by = String::from(by);
        self.held_for(layer)
            .filter(move |(_, held)| held.by == by)
            .map(|(segment, _)| segment)
    }

    /// Whether `by` holds the place at `at` of `on` for `layer`.
    pub fn holds(
        self,
        on: &str,
        at: u64,
        by: &str,
        layer: Option<&proto::StoredLayerName>,
    ) -> bool {
        self.all.iter().any(|segment| {
            segment.on == on
                && segment.at == at
                && matches!(&segment.r#use, Some(Use::Held(held))
                    if held.by == by && held.layer.as_ref() == layer)
        })
    }

    /// How many of the places of pool volume `on` from `from` up to `to` are
    /// held or sealed, each place listed counted.
    pub fn used_in(self, on: &str, from: u64, to: u64) -> usize {
        self.all
            .iter()
            .filter(|segment| {
                segment.on == on
                    && (from..to).contains(&segment.at)
                    && matches!(segment.r#use, Some(Use::Held(_) | Use::Sealed(_)))
            })
            .count()
    }

    /// Every place held or sealed, as (pool volume, at), in position order.
    pub fn taken(self) -> impl Iterator<Item = (&'a str, u64)> + 'a {
        self.all
            .iter()
            .filter(|segment| matches!(segment.r#use, Some(Use::Held(_) | Use::Sealed(_))))
            .map(|segment| (segment.on.as_str(), segment.at))
    }

    /// The pool volumes some place is listed on, by name.
    pub fn volumes(self) -> BTreeSet<&'a str> {
        self.all.iter().map(|segment| segment.on.as_str()).collect()
    }

    /// For each pool volume a place is listed on, by name, how many of its
    /// places are held and sealed.
    pub fn counts(self) -> BTreeMap<&'a str, Counts> {
        let mut counts: BTreeMap<&'a str, Counts> = BTreeMap::new();
        for segment in self.all {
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

/// Every write of the pool's places. Each is applied to the places in
/// position order.
impl State {
    /// Gives the place at `at` of `on` the use `held`: the first place listed
    /// there, or a new place appended when none is.
    pub(crate) fn hold(&mut self, on: &str, at: u64, held: &Use) {
        let all = &mut self.agreed_mut().segments;
        match all
            .iter_mut()
            .find(|known| known.on == on && known.at == at)
        {
            Some(known) => known.r#use = Some(held.clone()),
            None => all.push(proto::Segment {
                on: String::from(on),
                at,
                r#use: Some(held.clone()),
            }),
        }
    }

    /// Seals for `layer` every place held for it.
    pub(crate) fn seal_layer(&mut self, layer: &proto::StoredLayerName) {
        for segment in &mut self.agreed_mut().segments {
            if let Some(Use::Held(held)) = &segment.r#use
                && held.layer.as_ref() == Some(layer)
            {
                segment.r#use = sealed(layer);
            }
        }
    }

    /// Seals for `layer` the first place listed at `at` of `on`, or a new
    /// place appended when none is.
    pub(crate) fn seal_at(&mut self, on: &str, at: u64, layer: &proto::StoredLayerName) {
        let all = &mut self.agreed_mut().segments;
        match all
            .iter_mut()
            .find(|known| known.on == on && known.at == at)
        {
            Some(known) => known.r#use = sealed(layer),
            None => all.push(proto::Segment {
                on: String::from(on),
                at,
                r#use: sealed(layer),
            }),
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
        for segment in &mut self.agreed_mut().segments {
            let Some(Use::Held(held)) = &segment.r#use else {
                continue;
            };
            if held.layer.as_ref() != Some(layer) {
                continue;
            }
            if named.contains(&(segment.on.clone(), segment.at)) {
                segment.r#use = sealed(layer);
            } else if held.by == by {
                segment.r#use = free();
            }
        }
    }

    /// Frees the places sealed for `layer`, and with `held_too` those held
    /// for it as well.
    pub(crate) fn free_layer(&mut self, layer: &proto::StoredLayerName, held_too: bool) {
        for segment in &mut self.agreed_mut().segments {
            let freed = match &segment.r#use {
                Some(Use::Sealed(sealed)) => sealed.layer.as_ref() == Some(layer),
                Some(Use::Held(held)) => held_too && held.layer.as_ref() == Some(layer),
                Some(Use::Free(_)) | None => false,
            };
            if freed {
                segment.r#use = free();
            }
        }
    }

    /// Frees each place at `places` that `by` holds for `layer`.
    pub(crate) fn give_back(
        &mut self,
        by: &str,
        layer: Option<&proto::StoredLayerName>,
        places: &[proto::SegmentAt],
    ) {
        for named in places {
            for segment in &mut self.agreed_mut().segments {
                let theirs = segment.on == named.on
                    && segment.at == named.at
                    && matches!(
                        &segment.r#use,
                        Some(Use::Held(held)) if held.by == by && held.layer.as_ref() == layer
                    );
                if theirs {
                    segment.r#use = free();
                }
            }
        }
    }

    /// Hands the places `from` holds for any of `layers` to `to`.
    pub(crate) fn hand_over(
        &mut self,
        from: &str,
        to: &str,
        layers: &HashSet<proto::StoredLayerName>,
    ) {
        for segment in &mut self.agreed_mut().segments {
            if let Some(Use::Held(held)) = &mut segment.r#use
                && held.by == from
                && held
                    .layer
                    .as_ref()
                    .is_some_and(|layer| layers.contains(layer))
            {
                held.by = String::from(to);
            }
        }
    }
}

fn sealed(layer: &proto::StoredLayerName) -> Option<Use> {
    Some(Use::Sealed(proto::segment::Sealed {
        layer: Some(layer.clone()),
    }))
}

fn free() -> Option<Use> {
    Some(Use::Free(proto::segment::Free {}))
}
