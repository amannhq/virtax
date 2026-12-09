//! The cluster's state as a node holds it: the agreed state itself, which is
//! what is encoded, kept and handed to another node, and, beside it, what is
//! worked out from it so that applying a change costs by what the change
//! touches. What is beside it is never encoded and never compared: two
//! states are the same when their agreed parts are.
//!
//! The pool's places (the state's segments) are read and written only
//! through [`State::segments`] and the calls of `apply::pool`, so that what
//! keeps them can change without the code that applies changes.

use std::ops::{Deref, DerefMut};

use crate::proto;

/// The agreed state with what is worked out from it beside it.
///
/// It reads as the agreed state it holds. Every whole agreed state a node
/// takes in (opened from its keep, installed from a snapshot, copied, or
/// handed to a test) is made into one by [`State::from`], and a node gives
/// one out whole by [`State::into_proto`].
#[derive(Debug, Clone, Default)]
pub struct State {
    agreed: proto::State,
}

impl State {
    /// The agreed state alone.
    pub fn agreed(&self) -> &proto::State {
        &self.agreed
    }

    /// The agreed state, given out whole.
    pub fn into_proto(self) -> proto::State {
        self.agreed
    }

    /// The pool's places as the state lists them, in the state's order.
    pub fn segments(&self) -> crate::apply::Segments<'_> {
        crate::apply::Segments::of(&self.agreed)
    }

    /// The agreed state, for the pool's own calls to write its places.
    pub(crate) fn agreed_mut(&mut self) -> &mut proto::State {
        &mut self.agreed
    }
}

impl State {
    /// The state `rest` with the pool's places `segments`, in their order:
    /// what `rest` lists of them itself is replaced.
    pub fn from_ordered(
        rest: proto::State,
        segments: impl IntoIterator<Item = proto::Segment>,
    ) -> Self {
        let mut agreed = rest;
        crate::apply::replace_all(&mut agreed, segments);
        Self { agreed }
    }
}

impl From<proto::State> for State {
    fn from(agreed: proto::State) -> Self {
        Self { agreed }
    }
}

impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        self.agreed == other.agreed
    }
}

impl PartialEq<proto::State> for State {
    fn eq(&self, other: &proto::State) -> bool {
        self.agreed == *other
    }
}

impl Deref for State {
    type Target = proto::State;

    fn deref(&self) -> &proto::State {
        &self.agreed
    }
}

/// Writes every part of the agreed state but its segments, which are
/// written only by the pool's calls (`apply::pool`): a test of the sources
/// keeps any other code from naming them.
impl DerefMut for State {
    fn deref_mut(&mut self) -> &mut proto::State {
        &mut self.agreed
    }
}
