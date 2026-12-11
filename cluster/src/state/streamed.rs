//! The state sent row by row from rules 5: every row of each kind kept row
//! by row, kind by kind in the order of their keys, then the rest, as the
//! row `rest` of `#meta`; and the sum a receiver checks them by.

use sha2::Digest;

use super::State;
use super::keeper::{META, REST, REST_FORM, formed};
use super::keys::{EachKept, KEPT, Kept, KeptRows, each_kept, key_bytes, record};

/// How many bytes of rows one piece of a state sent row by row holds, at
/// most, but for a single row larger than that.
pub(crate) const PIECE_BYTES: usize = 1 << 20;

/// What a state sent row by row sums to: SHA-256 over each row's kind, key
/// and record, each as its length (eight bytes, big-endian) and its bytes.
pub(crate) struct Summed(sha2::Sha256);

impl Summed {
    pub(crate) fn new() -> Self {
        Self(sha2::Sha256::new())
    }

    pub(crate) fn add(&mut self, kind: &str, key: &[u8], record: &[u8]) {
        for part in [kind.as_bytes(), key, record] {
            self.0.update((part.len() as u64).to_be_bytes());
            self.0.update(part);
        }
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        self.0.finalize().to_vec()
    }
}

struct Stopped;

struct Giving<'a, F> {
    state: &'a State,
    each: &'a mut F,
}

impl<F: FnMut(&'static str, Vec<u8>, Vec<u8>) -> bool> EachKept for Giving<'_, F> {
    type Error = Stopped;

    fn kind<K: Kept>(&mut self) -> Result<(), Stopped> {
        for (key, row) in self.state.holding::<K>().keyed() {
            if !(self.each)(K::FIELD, key_bytes(&key), record(row)) {
                return Err(Stopped);
            }
        }
        Ok(())
    }
}

/// Gives `each` every row of `state` as it is sent row by row, in order:
/// `(kind, key, record)`. Stops, answering `false`, as soon as `each` does.
pub(crate) fn each_row(
    state: &State,
    mut each: impl FnMut(&'static str, Vec<u8>, Vec<u8>) -> bool,
) -> bool {
    let mut giving = Giving {
        state,
        each: &mut each,
    };
    if each_kept(&mut giving).is_err() {
        return false;
    }
    let rest = state.encode_but(KEPT);
    each(META, REST.to_vec(), formed(REST_FORM, &rest))
}
