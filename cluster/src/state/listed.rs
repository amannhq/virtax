//! A kind held as a list, its rows known by their position in it: rows are
//! only ever put last or written where they stand, so a position never
//! changes and blob order is position order. The rows are held in chunks a
//! copy shares until one of them writes a chunk, which it then copies alone.

use std::fmt::Debug;
use std::sync::Arc;

use rpds::VectorSync;

use super::table::tally;

/// A kind of the agreed state held as a [`Listed`].
pub trait Listing: 'static {
    /// The kind's field of the agreed state.
    const FIELD: &'static str;
    type Row: prost::Message + Default + Clone + PartialEq + Debug + Send + Sync + 'static;
}

const CHUNK: usize = 64;

/// The rows of a [`Listing`] in position order.
pub struct Listed<L: Listing> {
    chunks: VectorSync<Arc<Vec<L::Row>>>,
    len: u64,
}

impl<L: Listing> Default for Listed<L> {
    fn default() -> Self {
        Self {
            chunks: VectorSync::new_sync(),
            len: 0,
        }
    }
}

/// A copy shares every chunk; a write to either copies the chunk it writes.
impl<L: Listing> Clone for Listed<L> {
    fn clone(&self) -> Self {
        Self {
            chunks: self.chunks.clone(),
            len: self.len,
        }
    }
}

/// The same rows at the same positions.
impl<L: Listing> PartialEq for Listed<L> {
    fn eq(&self, other: &Self) -> bool {
        tally(0, 0, 2);
        self.len == other.len
            && self
                .chunks
                .iter()
                .zip(other.chunks.iter())
                .all(|(one, two)| Arc::ptr_eq(one, two) || one == two)
    }
}

impl<L: Listing> Debug for Listed<L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.chunks.iter().flat_map(|chunk| chunk.iter()))
            .finish()
    }
}

/// The chunk of `position` and its place in it.
fn split(position: u64) -> Option<(usize, usize)> {
    let chunk = usize::try_from(position / CHUNK as u64).ok()?;
    let within = usize::try_from(position % CHUNK as u64).ok()?;
    Some((chunk, within))
}

impl<L: Listing> Listed<L> {
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The row at `position`.
    pub fn get(&self, position: u64) -> Option<&L::Row> {
        tally(1, 0, 0);
        let (chunk, within) = split(position)?;
        self.chunks.get(chunk)?.get(within)
    }

    /// Every row in position order: a walk of the whole kind.
    pub fn rows(&self) -> impl Iterator<Item = &L::Row> + '_ {
        tally(0, 0, 1);
        self.chunks.iter().flat_map(|chunk| chunk.iter())
    }

    /// Every row with its position, in position order: a walk of the whole
    /// kind.
    pub fn positioned(&self) -> impl Iterator<Item = (u64, &L::Row)> + '_ {
        (0..).zip(self.rows())
    }

    /// Puts `row` last and answers its position.
    pub(crate) fn push(&mut self, row: L::Row) -> u64 {
        tally(0, 1, 0);
        let position = self.len;
        let last = self.chunks.len().checked_sub(1);
        match last.and_then(|last| self.chunks.get_mut(last)) {
            Some(chunk) if chunk.len() < CHUNK => Arc::make_mut(chunk).push(row),
            Some(_) | None => {
                let mut chunk = Vec::with_capacity(CHUNK);
                chunk.push(row);
                self.chunks.push_back_mut(Arc::new(chunk));
            }
        }
        self.len += 1;
        position
    }

    /// Writes `row` at `position` and answers the row it replaced; nothing
    /// changes when no row stands there.
    pub(crate) fn set(&mut self, position: u64, row: L::Row) -> Option<L::Row> {
        tally(0, 1, 0);
        let (chunk, within) = split(position)?;
        let chunk = self.chunks.get_mut(chunk)?;
        let held = Arc::make_mut(chunk).get_mut(within)?;
        Some(std::mem::replace(held, row))
    }

    /// Whether `self` and `other` hold the chunk of `position` in common: a
    /// copy shares every chunk neither has written since.
    #[cfg(test)]
    pub(crate) fn shares(&self, other: &Self, position: u64) -> bool {
        split(position)
            .and_then(|(chunk, _)| Some((self.chunks.get(chunk)?, other.chunks.get(chunk)?)))
            .is_some_and(|(one, two)| Arc::ptr_eq(one, two))
    }
}

/// Rows in their order, gathered chunk by chunk: never a whole list of them
/// beside the chunks.
impl<L: Listing> FromIterator<L::Row> for Listed<L> {
    fn from_iter<I: IntoIterator<Item = L::Row>>(rows: I) -> Self {
        let mut listed = Self::default();
        let mut chunk = Vec::with_capacity(CHUNK);
        for row in rows {
            chunk.push(row);
            listed.len += 1;
            if chunk.len() == CHUNK {
                let full = std::mem::replace(&mut chunk, Vec::with_capacity(CHUNK));
                listed.chunks.push_back_mut(Arc::new(full));
            }
        }
        if !chunk.is_empty() {
            listed.chunks.push_back_mut(Arc::new(chunk));
        }
        listed
    }
}

#[cfg(test)]
mod tests;
