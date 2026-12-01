use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;

/// How long a wait for a piece lasts before what was lent is looked at again
/// and the caller may see whether it is to stop.
const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// The pieces the engine moves memory in: at most `most` buffers of `size`
/// bytes, made when first needed and reused after. Taking one when none is
/// free and no more may be made waits until one comes back.
pub struct Pieces {
    size: usize,
    most: usize,
    held: Mutex<Held>,
    returned: Condvar,
}

#[derive(Default)]
struct Held {
    free: Vec<Vec<u8>>,
    lent: Vec<Bytes>,
    made: usize,
    out: usize,
    most_out: usize,
}

impl Pieces {
    pub fn new(most: usize, size: usize) -> Self {
        assert!(most > 0, "a pool of pieces holds at least one");
        Self {
            size,
            most,
            held: Mutex::default(),
            returned: Condvar::new(),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A piece of `len` bytes, at most the pool's size: a free one, one made
    /// now if fewer than `most` exist, or else the first that comes back.
    /// `None` only once `stopped` says so.
    pub fn take(&self, len: usize, stopped: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        assert!(len <= self.size, "a piece is at most {} bytes", self.size);
        let mut held = self.held();
        loop {
            reclaim(&mut held);
            if let Some(mut piece) = held.free.pop() {
                held.out += 1;
                held.most_out = held.most_out.max(held.out);
                piece.resize(len, 0);
                return Some(piece);
            }
            if held.made < self.most {
                held.made += 1;
                held.out += 1;
                held.most_out = held.most_out.max(held.out);
                return Some(vec![0; len]);
            }
            if stopped() {
                return None;
            }
            held = self
                .returned
                .wait_timeout(held, LOOK_AGAIN)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Takes `piece` back for the next taker.
    pub fn give(&self, mut piece: Vec<u8>) {
        piece.resize(self.size, 0);
        let mut held = self.held();
        held.out -= 1;
        held.free.push(piece);
        drop(held);
        self.returned.notify_one();
    }

    /// Takes `piece` back once whoever it was lent to has let go of it, as a
    /// write lets go of its bytes when it is done.
    pub fn lend(&self, piece: Bytes) {
        let mut held = self.held();
        held.out -= 1;
        held.lent.push(piece);
        reclaim(&mut held);
        drop(held);
        self.returned.notify_one();
    }

    /// Wakes a taker to look again at what was lent.
    pub fn nudge(&self) {
        self.returned.notify_all();
    }

    /// Counts out a piece that will not come back, as a failed read drops its
    /// buffer, so that one more may be made in its place.
    pub fn lost(&self) {
        let mut held = self.held();
        held.out -= 1;
        held.made -= 1;
        drop(held);
        self.returned.notify_one();
    }

    /// How many pieces exist now, and the most that were ever out at once.
    pub fn counts(&self) -> (usize, usize) {
        let held = self.held();
        (held.made, held.most_out)
    }
}

fn reclaim(held: &mut Held) {
    let lent = std::mem::take(&mut held.lent);
    for piece in lent {
        match piece.try_into_mut() {
            Ok(piece) => held.free.push(Vec::from(piece)),
            Err(piece) => held.lent.push(piece),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use super::*;

    const SIZE: usize = 4096;

    #[test]
    fn far_more_pieces_than_the_pool_holds_are_moved_and_none_is_made_past_it() {
        let pieces = Arc::new(Pieces::new(4, SIZE));
        let moved = Arc::new(AtomicUsize::new(0));
        let workers: Vec<_> = (0..8)
            .map(|worker| {
                let (pieces, moved) = (Arc::clone(&pieces), Arc::clone(&moved));
                thread::spawn(move || {
                    for round in 0..250 {
                        let mut piece = pieces.take(SIZE, &|| false).expect("a piece");
                        piece.fill(u8::try_from((worker + round) % 251).unwrap());
                        thread::yield_now();
                        moved.fetch_add(1, Ordering::Relaxed);
                        pieces.give(piece);
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(moved.load(Ordering::Relaxed), 2000);
        let (made, most_out) = pieces.counts();
        assert!(made <= 4, "{made} pieces were made for a pool of 4");
        assert!(most_out <= 4, "{most_out} pieces were out at once");
    }

    #[test]
    fn a_lent_piece_comes_back_once_its_borrower_lets_go_and_is_the_same_buffer() {
        let pieces = Pieces::new(1, SIZE);
        let piece = pieces.take(SIZE, &|| false).expect("a piece");
        let at = piece.as_ptr();
        let lent = Bytes::from(piece);
        let borrowed = lent.slice(..100);
        pieces.lend(lent);
        let later = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(borrowed);
        });
        let again = pieces
            .take(SIZE, &|| false)
            .expect("the lent piece comes back");
        later.join().unwrap();
        assert_eq!(again.as_ptr(), at, "the same buffer is reused");
        assert_eq!(pieces.counts().0, 1);
    }

    #[test]
    fn a_piece_is_as_long_as_asked_whatever_length_it_was_lent_or_given_back_at() {
        let pieces = Pieces::new(1, SIZE);
        let short = pieces.take(100, &|| false).expect("a piece");
        assert_eq!(short.len(), 100);
        pieces.lend(Bytes::from(short));
        let whole = pieces
            .take(SIZE, &|| false)
            .expect("the lent piece comes back");
        assert_eq!(whole.len(), SIZE, "a piece lent short is taken again whole");
        pieces.give(whole);
        assert_eq!(pieces.take(10, &|| false).expect("a piece").len(), 10);
    }

    #[test]
    fn taking_from_an_empty_pool_waits_and_a_stop_ends_the_wait() {
        let pieces = Pieces::new(1, SIZE);
        let held = pieces.take(SIZE, &|| false).expect("a piece");
        assert_eq!(pieces.take(SIZE, &|| true), None);
        pieces.give(held);
        assert!(pieces.take(SIZE, &|| false).is_some());
    }

    #[test]
    fn a_lost_piece_is_made_again_without_going_past_the_pool() {
        let pieces = Pieces::new(2, SIZE);
        let first = pieces.take(SIZE, &|| false).expect("a piece");
        let _second = pieces.take(SIZE, &|| false).expect("a piece");
        drop(first);
        pieces.lost();
        let _third = pieces
            .take(SIZE, &|| false)
            .expect("one is made in place of the lost one");
        assert_eq!(pieces.counts().0, 2);
        assert_eq!(pieces.take(SIZE, &|| true), None, "no third piece is made");
    }
}
