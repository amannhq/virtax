//! A kind's key as the bytes a store keeps it under, and a row as the record
//! it keeps under that key. Both are a format: from rules 5 they are on disk
//! for good, and a store written by one build is read by every build after.
//!
//! A key is written part by part: a number as its eight bytes with the
//! larger end first; a string or a run of bytes as its bytes, each 0x00 of
//! them written 0x00 0xFF, then 0x00 0x00 to end it; a key of several parts
//! as each part in turn; a key that is one of several shapes as one byte
//! that names the shape, then the shape's parts. Every part says where it
//! ends, so the bytes of a key sort as the key does, and a key is read back
//! from its bytes alone.
//!
//! A row's record is the row's message as prost encodes it, with no field
//! number and no length before it: the bytes the whole agreed state holds
//! for the row inside its kind's field.

use prost::Message;

use super::kinds::{Feeds, Holding, Registered};
use super::table::{Field, Kind, Table};

/// A key that is written as bytes which sort as the key does.
pub(crate) trait KeyBytes: Ord + Sized {
    /// Appends this key's bytes to `into`.
    fn write_key(&self, into: &mut Vec<u8>);

    /// Reads one key from the front of `from`, leaving what follows it.
    fn read_key(from: &mut &[u8]) -> Result<Self, KeyUnread>;
}

/// Why bytes are not a key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum KeyUnread {
    #[error("a key's number needs 8 bytes and {left} are left")]
    Short { left: usize },
    #[error("a key's string or bytes are not ended by 0x00 0x00")]
    Unended,
    #[error(
        "a key's string or bytes hold 0x00 followed by {after:#04x}, which is neither 0xff nor the end"
    )]
    Escape { after: u8 },
    #[error("a key's string is not UTF-8")]
    NotUtf8,
    #[error("{left} bytes are left after the key")]
    Trailing { left: usize },
}

/// The bytes `key` is kept under.
pub(crate) fn key_bytes<K: KeyBytes>(key: &K) -> Vec<u8> {
    let mut bytes = Vec::new();
    key.write_key(&mut bytes);
    bytes
}

/// The key kept under `bytes`, which must hold that key and nothing else.
pub(crate) fn from_key_bytes<K: KeyBytes>(bytes: &[u8]) -> Result<K, KeyUnread> {
    let mut left = bytes;
    let key = K::read_key(&mut left)?;
    match left.len() {
        0 => Ok(key),
        left => Err(KeyUnread::Trailing { left }),
    }
}

impl KeyBytes for u64 {
    fn write_key(&self, into: &mut Vec<u8>) {
        into.extend_from_slice(&self.to_be_bytes());
    }

    fn read_key(from: &mut &[u8]) -> Result<Self, KeyUnread> {
        let Some((number, rest)) = from.split_first_chunk::<8>() else {
            return Err(KeyUnread::Short { left: from.len() });
        };
        *from = rest;
        Ok(u64::from_be_bytes(*number))
    }
}

const END: u8 = 0x00;
const ESCAPED: u8 = 0xFF;

fn write_run(run: &[u8], into: &mut Vec<u8>) {
    into.reserve(run.len() + 2);
    for byte in run {
        into.push(*byte);
        if *byte == END {
            into.push(ESCAPED);
        }
    }
    into.extend_from_slice(&[END, END]);
}

fn read_run(from: &mut &[u8]) -> Result<Vec<u8>, KeyUnread> {
    let mut run = Vec::new();
    let mut left = from.iter();
    loop {
        match left.next() {
            None => return Err(KeyUnread::Unended),
            Some(&END) => match left.next() {
                Some(&END) => break,
                Some(&ESCAPED) => run.push(END),
                Some(&after) => return Err(KeyUnread::Escape { after }),
                None => return Err(KeyUnread::Unended),
            },
            Some(&byte) => run.push(byte),
        }
    }
    *from = left.as_slice();
    Ok(run)
}

impl KeyBytes for Vec<u8> {
    fn write_key(&self, into: &mut Vec<u8>) {
        write_run(self, into);
    }

    fn read_key(from: &mut &[u8]) -> Result<Self, KeyUnread> {
        read_run(from)
    }
}

impl KeyBytes for String {
    fn write_key(&self, into: &mut Vec<u8>) {
        write_run(self.as_bytes(), into);
    }

    fn read_key(from: &mut &[u8]) -> Result<Self, KeyUnread> {
        String::from_utf8(read_run(from)?).map_err(|_| KeyUnread::NotUtf8)
    }
}

impl<A: KeyBytes, B: KeyBytes> KeyBytes for (A, B) {
    fn write_key(&self, into: &mut Vec<u8>) {
        self.0.write_key(into);
        self.1.write_key(into);
    }

    fn read_key(from: &mut &[u8]) -> Result<Self, KeyUnread> {
        Ok((A::read_key(from)?, B::read_key(from)?))
    }
}

impl<A: KeyBytes, B: KeyBytes, C: KeyBytes> KeyBytes for (A, B, C) {
    fn write_key(&self, into: &mut Vec<u8>) {
        self.0.write_key(into);
        self.1.write_key(into);
        self.2.write_key(into);
    }

    fn read_key(from: &mut &[u8]) -> Result<Self, KeyUnread> {
        Ok((A::read_key(from)?, B::read_key(from)?, C::read_key(from)?))
    }
}

/// The record `row` is kept as. A row with a protobuf map in it, at any
/// depth (a machine's labels, a store's sealed secrets), is written with the
/// map's entries in the order of a hash map, which is not the same on every
/// node nor at every write: two records of one row can differ as bytes, so
/// records are compared as the rows they decode to, never as bytes.
pub(crate) fn record<R: Message>(row: &R) -> Vec<u8> {
    row.encode_to_vec()
}

/// The row kept as `record`.
pub(crate) fn from_record<R: Message + Default>(record: &[u8]) -> Result<R, prost::DecodeError> {
    R::decode(record)
}

/// A kind held in [`super::Tables`] that a store keeps row by row: its key
/// is written as [`KeyBytes`], and its holding gives each row with its key
/// and is made again from rows read in key order. Only [`kept!`]'s list
/// implements it; a kind held and not listed there is kept whole with the
/// rest.
pub(crate) trait Kept: Registered<Holding: KeptRows> + Field<Key: KeyBytes> {}

type KeyOf<H> = <<H as Holding>::Kind as Field>::Key;
type RowOf<H> = <<H as Holding>::Kind as Field>::Row;

/// A holding whose rows a store keeps under their keys.
pub(crate) trait KeptRows: Holding {
    /// Every row with its key: a walk of the whole kind.
    fn keyed(&self) -> impl Iterator<Item = (KeyOf<Self>, &RowOf<Self>)>;

    /// The holding of `rows`, each under the key a store kept it under, in
    /// key order; refused when a row is not one the holding can have under
    /// its key.
    fn from_keyed(rows: Vec<(KeyOf<Self>, RowOf<Self>)>) -> Result<Self, NotHeld>;
}

/// Why rows a store kept under their keys are not a holding.
#[derive(Debug, thiserror::Error)]
pub(crate) enum NotHeld {
    #[error("the row kept under key {key} has key {own}")]
    OtherKey { key: String, own: String },
    #[error("the row kept under key {key} has no key")]
    NoKey { key: String },
    #[error("no row is kept at place {at}, and the places of a list follow one another from 0")]
    Hole { at: u64 },
    #[error("{0}")]
    Unreadable(#[from] super::Unreadable),
}

impl<K: Kind + Feeds> KeptRows for Table<K> {
    fn keyed(&self) -> impl Iterator<Item = (K::Key, &K::Row)> {
        self.ordered_rows().map(|row| (K::key(row), row))
    }

    fn from_keyed(rows: Vec<(K::Key, K::Row)>) -> Result<Self, NotHeld> {
        for (key, row) in &rows {
            if !K::keyed(row) {
                return Err(NotHeld::NoKey {
                    key: format!("{key:?}"),
                });
            }
            let own = K::key(row);
            if own != *key {
                return Err(NotHeld::OtherKey {
                    key: format!("{key:?}"),
                    own: format!("{own:?}"),
                });
            }
        }
        Ok(<Self as Holding>::of(
            rows.into_iter().map(|(_, row)| Ok(row)),
        )?)
    }
}

/// Each kind of [`kept!`]'s list in turn, given to `kind`.
pub(crate) trait EachKept {
    type Error;

    fn kind<K: Kept>(&mut self) -> Result<(), Self::Error>;
}

/// The one list of the kinds held that are kept row by row, one line a
/// kind, in the order the agreed state declares their fields. It asks
/// nothing of [`held!`](super::kinds)'s list: a kind joins this one once its
/// key is written as bytes.
macro_rules! kept {
    (
        $($kind:ty),+ $(,)?
        $(; #[cfg(test)] tests: $($test:ty),+ $(,)?)?
    ) => {
        $(impl Kept for $kind {})+
        $($(#[cfg(test)] impl Kept for $test {})+)?

        /// Gives `visit` each kind kept row by row, in the order of the
        /// list, test kinds last.
        pub(crate) fn each_kept<V: EachKept>(visit: &mut V) -> Result<(), V::Error> {
            $(visit.kind::<$kind>()?;)+
            $($(#[cfg(test)] visit.kind::<$test>()?;)+)?
            Ok(())
        }

        /// The fields of the kinds kept row by row, in the order of the list.
        pub(crate) const KEPT: &[&str] = &[$(<$kind as Field>::FIELD,)+];

        /// Each kind kept row by row, test kinds too: its field, the type of
        /// its key and that type's name, for the tests that hold every kind's
        /// key to the format.
        #[cfg(test)]
        pub(super) const KEPT_KEYS: &[(&str, fn() -> std::any::TypeId, fn() -> &'static str)] = &[
            $((
                <$kind as Field>::FIELD,
                std::any::TypeId::of::<<$kind as Field>::Key>,
                std::any::type_name::<<$kind as Field>::Key>,
            ),)+
            $($((
                <$test as Field>::FIELD,
                std::any::TypeId::of::<<$test as Field>::Key>,
                std::any::type_name::<<$test as Field>::Key>,
            ),)+)?
        ];
    };
}

kept!(
    super::Members,
    super::Accounts;
    #[cfg(test)] tests:
    super::tests::holdings::Clashing,
    super::tests::holdings::Numbered,
);
