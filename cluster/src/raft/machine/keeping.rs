//! Keeps the state in its store of rows on a thread of its own, so that
//! applying never waits for a keep. Applying hands each batch's position,
//! what its changes touched and the version readers were handed with it;
//! the keeper takes what is waiting, lays every waiting hand over the first
//! into one keep, and writes it. Readers are handed a version before it is
//! kept, so they never wait for a keep either; the log is let go of only up
//! to the last keep that is durable.
//!
//! The hands wait in a channel of [`WAITING`] at most. When it is full,
//! applying does not wait: it lays what it hands over what it could not hand
//! the last time, and hands the two as one when the channel has room. What
//! waits is bounded by the rows the changes since the last keep touched,
//! merged by key, never by how many changes there were.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::state::{Keeper, KeptAt, State, Touched};

/// How many hands wait for the keeper, at most.
pub(super) const WAITING: usize = 4;

/// How long the keeper waits before it writes again after a keep failed:
/// what that keep held is written with the next, never dropped.
const AFTER_A_FAILED_KEEP: Duration = Duration::from_millis(100);

/// A batch applied: where it ends, what its changes touched, and the
/// version readers were handed with it, shared and never copied for a keep.
pub(super) struct Hand {
    pub(super) at: KeptAt,
    pub(super) touched: Touched,
    pub(super) state: Arc<State>,
}

impl Hand {
    /// This and then `later`, as one keep over both.
    fn then(&mut self, later: Hand) {
        self.touched.then(later.touched);
        self.at = later.at;
        self.state = later.state;
    }
}

/// What the keeper has made durable, and what stops it.
#[derive(Default)]
struct Kept {
    /// The position of the last keep that is durable.
    durable: Option<KeptAt>,
    /// Why the last keep failed, while no keep after it has ended well.
    failed: Option<String>,
    /// Whether the keeper writes nothing for now: for the tests of a keeper
    /// that falls behind.
    stalled: bool,
    /// Whether the keeper ends without writing what it holds: for the tests
    /// of a node killed between applying and keeping.
    killed: bool,
}

struct Shared {
    kept: Mutex<Kept>,
    moved: Condvar,
}

impl Shared {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How far the log may be purged once a keep at `durable` is durable: one
/// past it.
pub(super) fn purge_bound(durable: Option<&KeptAt>) -> u64 {
    durable
        .and_then(|at| at.applied.as_ref())
        .map_or(0, |id| id.index + 1)
}

pub(super) struct Keeping {
    hand: Option<SyncSender<Hand>>,
    /// What applying could not hand while the channel was full, laid over
    /// one another.
    unhanded: Option<Hand>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Keeping {
    /// Starts the keeper over `keeper`, whose store stands at `durable`. It
    /// tells the log how far it may be purged through `kept_at`, and only
    /// once a keep is durable.
    pub(super) fn start(
        keeper: Keeper,
        durable: Option<KeptAt>,
        kept_at: Arc<AtomicU64>,
    ) -> io::Result<Self> {
        kept_at.store(purge_bound(durable.as_ref()), Ordering::Release);
        let shared = Arc::new(Shared {
            kept: Mutex::new(Kept {
                durable,
                ..Kept::default()
            }),
            moved: Condvar::new(),
        });
        let (hand, hands) = std::sync::mpsc::sync_channel(WAITING);
        let keeping = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name(String::from("state-keeper"))
            .spawn(move || keep(keeper, &hands, &keeping, &kept_at))?;
        Ok(Self {
            hand: Some(hand),
            unhanded: None,
            shared,
            thread: Some(thread),
        })
    }

    /// Hands a batch applied to the keeper without waiting: laid over what
    /// could not be handed before, and kept back again when the channel is
    /// full.
    pub(super) fn hand(&mut self, hand: Hand) {
        let hand = match self.unhanded.take() {
            Some(mut unhanded) => {
                unhanded.then(hand);
                unhanded
            }
            None => hand,
        };
        let Some(sender) = &self.hand else {
            self.unhanded = Some(hand);
            return;
        };
        match sender.try_send(hand) {
            Ok(()) => {}
            Err(TrySendError::Full(hand)) => self.unhanded = Some(hand),
            Err(TrySendError::Disconnected(hand)) => {
                tracing::error!("the state's keeper is gone: what is applied is no longer kept");
                self.hand = None;
                self.unhanded = Some(hand);
            }
        }
    }

    /// Hands what applying kept back, waiting for room if it must: before a
    /// snapshot, a snapshot installed and a stop, never in applying.
    fn flush(&mut self) {
        if let (Some(sender), Some(hand)) = (&self.hand, self.unhanded.take())
            && let Err(failed) = sender.send(hand)
        {
            self.unhanded = Some(failed.0);
        }
    }

    /// Hands what waits and waits until a keep at `at` or later is durable;
    /// an error when the keeper is gone, or when a keep failed and none
    /// after it ended well.
    pub(super) fn kept(&mut self, at: &KeptAt) -> io::Result<()> {
        self.flush();
        if self.hand.is_none() {
            return Err(io::Error::other(
                "the state's keeper is gone: what is applied is no longer kept",
            ));
        }
        let index = |kept: Option<&KeptAt>| {
            kept.and_then(|kept| kept.applied.as_ref())
                .map(|id| id.index)
        };
        let wanted = index(Some(at));
        let mut kept = self.shared.kept();
        while index(kept.durable.as_ref()) < wanted {
            if let Some(failed) = &kept.failed {
                return Err(io::Error::other(failed.clone()));
            }
            kept = self
                .shared
                .moved
                .wait(kept)
                .unwrap_or_else(PoisonError::into_inner);
        }
        Ok(())
    }

    /// The position of the last keep that is durable.
    #[cfg(test)]
    pub(super) fn durable(&self) -> Option<KeptAt> {
        self.shared.kept().durable.clone()
    }

    /// Stops the keeper writing until [`Keeping::go_on`]: for the tests of
    /// a keeper that falls behind.
    #[cfg(test)]
    pub(super) fn stall(&self) {
        self.shared.kept().stalled = true;
    }

    #[cfg(test)]
    pub(super) fn go_on(&self) {
        self.shared.kept().stalled = false;
        self.shared.moved.notify_all();
    }

    /// Ends the keeper without writing what it holds or what applying held
    /// back, as a node killed between applying and keeping would.
    #[cfg(test)]
    pub(super) fn kill(&mut self) {
        self.unhanded = None;
        self.hand = None;
        self.shared.kept().killed = true;
        self.shared.moved.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// Whether applying holds back a hand the channel had no room for.
    #[cfg(test)]
    pub(super) fn holds_back(&self) -> bool {
        self.unhanded.is_some()
    }

    /// Writes what was handed and ends the thread.
    pub(super) fn stop(&mut self) {
        self.flush();
        self.hand = None;
        self.go_on_for_good();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("the state's keeper ended in a panic");
        }
    }

    fn go_on_for_good(&self) {
        self.shared.kept().stalled = false;
        self.shared.moved.notify_all();
    }
}

impl Drop for Keeping {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The keeper's thread: takes a hand, lays every hand waiting over it, and
/// writes them as one keep, until applying lets go of the channel. A keep
/// that fails is written again with what comes after it; once applying has
/// let go, a keep that fails is the last tried.
fn keep(mut keeper: Keeper, hands: &Receiver<Hand>, shared: &Shared, kept_at: &AtomicU64) {
    let mut writing: Option<Hand> = None;
    loop {
        let mut hand = match writing.take() {
            Some(hand) => hand,
            None => match hands.recv() {
                Ok(hand) => hand,
                Err(_) => return,
            },
        };
        let mut let_go = merged(&mut hand, hands);
        {
            let mut kept = shared.kept();
            while kept.stalled && !kept.killed {
                kept = shared
                    .moved
                    .wait(kept)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if kept.killed {
                return;
            }
        }
        let_go |= merged(&mut hand, hands);
        match keeper.keep(&hand.at, &hand.touched, &hand.state) {
            Ok(_) => {
                if let Err(error) = keeper.check(&hand.at, &hand.state) {
                    tracing::warn!(%error, at = ?hand.at.applied, "a part of the store could not be checked after its keep");
                }
                kept_at.store(purge_bound(Some(&hand.at)), Ordering::Release);
                let mut kept = shared.kept();
                kept.durable = Some(hand.at);
                kept.failed = None;
                drop(kept);
                shared.moved.notify_all();
            }
            Err(error) => {
                tracing::error!(%error, at = ?hand.at.applied, "the state could not be kept; what it held is written with the next keep");
                shared.kept().failed = Some(error.to_string());
                shared.moved.notify_all();
                if let_go {
                    tracing::error!(at = ?hand.at.applied, "the state's keeper stops with its last keep failed: the node starts again from the keep before and replays the log after it");
                    return;
                }
                writing = Some(hand);
                std::thread::sleep(AFTER_A_FAILED_KEEP);
            }
        }
    }
}

/// Lays every hand waiting over `hand`; whether applying has let go of the
/// channel.
fn merged(hand: &mut Hand, hands: &Receiver<Hand>) -> bool {
    loop {
        match hands.try_recv() {
            Ok(more) => hand.then(more),
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => return true,
        }
    }
}
