//! The cluster's state as a node holds it: the agreed state itself, which is
//! what is encoded, kept and handed to another node, and, beside it, what is
//! worked out from it so that applying a change costs by what the change
//! touches. What is beside it is never encoded and never compared: two
//! states are the same when their agreed parts are.
//!
//! The pool's places (the state's segments) are read and written only
//! through [`State::segments`] and the calls of `apply::pool`, so that what
//! keeps them can change without the code that applies changes.
//!
//! A kind held as a table ([`kinds`]) is out of the agreed state's own lists
//! while the state is held: it is read with [`State::table`] and written with
//! [`State::put`] and [`State::delete`], and given back at its place in the
//! agreed state whenever the state is given out whole ([`State::whole`],
//! [`State::encode`], [`State::into_proto`]).
//!
//! # How to add an index
//!
//! An index finds a kind's rows by a value worked out from each row. It is
//! derived: built from the rows whenever a state is taken in, kept in the
//! same put and delete as the rows, and never written anywhere, so adding,
//! changing or removing one needs no migration and no raise of the rules,
//! unless an outcome of applying a change comes to depend on it (then that
//! change of outcome needs the raise, not the index). Each value a row is
//! found under costs one entry: the value and the key, and about 60 bytes
//! of tree around them.
//!
//! Declare it with [`index!`](crate::index) next to the kind, list it in the
//! kind's [`indexes!`](crate::indexes), and ask it through the kind's
//! [`Table`]:
//!
//! ```ignore
//! // plain: one value a row
//! index!(ByWorker on Machines: String = |m| Some(m.on.clone()));
//! // composite, for a paged list in creation order
//! index!(ByMade on Disks: (u64, String) = |d| Some((made_secs(d), d.id.clone())));
//! // several values a row: one entry each
//! index!(ByLabel on Machines: (String, String) = |m| labels(m).map(|(k, v)| (k.clone(), v.clone())));
//! // partial: a row with no value is not in the index
//! index!(FreeByVolume on Places: String = |p| free(p).then(|| p.on.clone()));
//! // unique: a put that would make two rows hold one value is refused
//! index!(unique ByHostname on Hosts: String = |h| Some(h.hostname.clone()));
//!
//! indexes!(MachineIndexes for Machines { ByWorker, ByLabel });
//! indexes!(HostIndexes for Hosts { ByZone; unique ByHostname });
//!
//! let on_w1 = state.table::<Machines>().on::<ByWorker>(&"w1".into());
//! let page = state.table::<Disks>().after::<ByMade>((&last_made, &last_id), 50);
//! let free = state.table::<Places>().count::<FreeByVolume>(&"storage-1".into());
//! ```
//!
//! Return an `Option` or an iterator from the closure, never a `Vec`: a put
//! then builds nothing for the index but its entry. A read that needs two
//! conditions goes through the narrower index and filters the other. And a
//! test of a read or a change says what it may touch:
//! `assert!(state.cost_of(|| list()).fits(20, 0))`, at most 20 rows and no
//! walk of a whole kind.

use std::ops::{Deref, DerefMut};

use crate::proto;

pub mod declare;
pub mod kinds;
pub mod table;
pub mod touched;

pub use kinds::{Accounts, Held, Tables};
pub use table::{Clash, Cost, Entries, Has, Index, Indexes, Kind, NoIndexes, SameKey, Table};
pub use touched::{Rows, Touched, Written};

/// The agreed state with what is worked out from it beside it.
///
/// It reads as the agreed state it holds, but for the kinds held as tables.
/// Every whole agreed state a node takes in (opened from its keep, installed
/// from a snapshot, copied, or handed to a test) is made into one by
/// [`State::from`], and a node gives one out whole by [`State::into_proto`],
/// [`State::whole`] or [`State::encode`].
#[derive(Debug, Default)]
pub struct State {
    /// The agreed state without the kinds held as tables.
    agreed: proto::State,
    tables: Tables,
    touched: Touched,
}

/// A copy shares every part of the tables it did not change, and carries
/// nothing of what the writes to the original touched.
impl Clone for State {
    fn clone(&self) -> Self {
        Self {
            agreed: self.agreed.clone(),
            tables: self.tables.clone(),
            touched: Touched::default(),
        }
    }
}

impl State {
    /// The agreed state taken in whole; refused when a kind held as a table
    /// lists two rows of one key.
    pub fn taken(mut agreed: proto::State) -> Result<Self, SameKey> {
        let mut touched = Touched::default();
        let tables = Tables::taken(&mut agreed, &mut touched)?;
        Ok(Self {
            agreed,
            tables,
            touched,
        })
    }

    /// The agreed state, given out whole.
    pub fn into_proto(self) -> proto::State {
        let mut agreed = self.agreed;
        self.tables.given(&mut agreed);
        agreed
    }

    /// The agreed state, copied out whole.
    pub fn whole(&self) -> proto::State {
        self.clone().into_proto()
    }

    /// The agreed state written whole, byte for byte as prost writes the
    /// state [`State::whole`] gives.
    pub fn encode(&self) -> Vec<u8> {
        self.tables.encoded(&self.agreed)
    }

    /// [`State::encode`], under prost's name, so that a call that would
    /// otherwise reach the bare agreed state through `Deref` writes it whole.
    pub fn encode_to_vec(&self) -> Vec<u8> {
        self.encode()
    }

    /// prost's other ways to write or read a message, which through `Deref`
    /// would reach the bare agreed state without its tables: shadowed here,
    /// written whole, and deprecated so that a caller does not build.
    #[deprecated(note = "write the state with State::encode")]
    pub fn encode_raw(&self, into: &mut impl prost::bytes::BufMut) {
        into.put_slice(&self.encode());
    }

    #[deprecated(note = "write the state with State::encode")]
    pub fn encode_length_delimited_to_vec(&self) -> Vec<u8> {
        let whole = self.encode();
        let mut into = Vec::with_capacity(whole.len() + 10);
        prost::encoding::encode_varint(whole.len() as u64, &mut into);
        into.extend_from_slice(&whole);
        into
    }

    #[deprecated(note = "write the state with State::encode")]
    pub fn encode_length_delimited(
        &self,
        into: &mut impl prost::bytes::BufMut,
    ) -> Result<(), prost::EncodeError> {
        #[allow(deprecated, reason = "the one way it is written")]
        into.put_slice(&self.encode_length_delimited_to_vec());
        Ok(())
    }

    #[deprecated(note = "take a state in whole with State::taken")]
    pub fn merge(&mut self, from: impl prost::bytes::Buf) -> Result<(), prost::DecodeError> {
        let mut whole = self.whole();
        prost::Message::merge(&mut whole, from)?;
        *self = Self::from(whole);
        Ok(())
    }

    #[deprecated(note = "take a state in whole with State::taken")]
    pub fn merge_length_delimited(
        &mut self,
        from: impl prost::bytes::Buf,
    ) -> Result<(), prost::DecodeError> {
        let mut whole = self.whole();
        prost::Message::merge_length_delimited(&mut whole, from)?;
        *self = Self::from(whole);
        Ok(())
    }

    #[deprecated(note = "make an empty state with State::default")]
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// How long [`State::encode`] is, without writing it.
    pub fn encoded_len(&self) -> usize {
        prost::Message::encoded_len(&self.agreed) + self.tables.encoded_len()
    }

    /// A kind held as a table.
    pub fn table<K: Held>(&self) -> &Table<K> {
        K::table(&self.tables)
    }

    /// Puts `row` under its key, as [`Table`] says, and notes it touched.
    /// A kind with a unique index can be refused, and its change's code then
    /// refuses the change in its own words; a kind without one cannot.
    pub fn put<K: Held>(
        &mut self,
        row: K::Row,
    ) -> Result<Option<K::Row>, <K::Indexes as Indexes<K>>::Clash> {
        let key = K::key(&row);
        let before = K::table_mut(&mut self.tables).put(row.clone())?;
        self.touched.wrote::<K>(key, before.clone(), Some(row));
        Ok(before)
    }

    /// Takes the row of `key` out, as [`Table`] says, and notes it touched.
    pub fn delete<K: Held>(&mut self, key: &K::Key) -> Option<K::Row> {
        let before = K::table_mut(&mut self.tables).delete(key);
        if before.is_some() {
            self.touched.wrote::<K>(key.clone(), before.clone(), None);
        }
        before
    }

    /// What `call` read and wrote of this state's tables (and of every copy
    /// that shares them): for the tests that hold a read or a change to what
    /// it touches, e.g. `assert!(state.cost_of(|| list()).fits(20, 0))`.
    #[cfg(any(test, feature = "counted"))]
    pub fn cost_of(&self, call: impl FnOnce()) -> Cost {
        let _ = self.tables.cost();
        call();
        self.tables.cost()
    }

    /// What the writes touched since the last take, or since the state was
    /// taken in whole.
    pub fn take_touched(&mut self) -> Touched {
        std::mem::take(&mut self.touched)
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
        Self::from(agreed)
    }
}

impl From<proto::State> for State {
    fn from(agreed: proto::State) -> Self {
        Self::taken(agreed)
            .unwrap_or_else(|same| panic!("an agreed state a node holds lists {same}"))
    }
}

impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        self.agreed == other.agreed && self.tables == other.tables
    }
}

impl PartialEq<proto::State> for State {
    fn eq(&self, other: &proto::State) -> bool {
        self.whole() == *other
    }
}

impl Deref for State {
    type Target = proto::State;

    fn deref(&self) -> &proto::State {
        &self.agreed
    }
}

/// Writes every part of the agreed state but its segments, which are
/// written only by the pool's calls (`apply::pool`), and the kinds held as
/// tables, which are written with [`State::put`] and [`State::delete`]: their
/// fields are deprecated, so naming them anywhere else does not build.
impl DerefMut for State {
    fn deref_mut(&mut self) -> &mut proto::State {
        &mut self.agreed
    }
}

#[cfg(test)]
mod tests;
