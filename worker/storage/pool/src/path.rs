use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::command::lock;
use crate::pdu::AnaState;

/// What one path is to one volume, as its target last said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Nothing has been read through the path yet.
    Unread,
    Ana(AnaState),
    /// The path's controller does not have the volume attached.
    Unattached,
    /// The path tells the volume otherwise than the paths that serve it.
    Disagrees,
    /// No controller could be set up or kept on the path.
    Unreachable,
}

impl Access {
    /// Whether a path in this state may serve: optimized or non-optimized.
    pub const fn may_serve(self) -> bool {
        self.rank().is_some()
    }

    const fn rank(self) -> Option<u8> {
        match self {
            Self::Ana(AnaState::Optimized) => Some(0),
            Self::Ana(AnaState::NonOptimized) => Some(1),
            _ => None,
        }
    }
}

impl fmt::Display for Access {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unread => "not read yet",
            Self::Ana(AnaState::Optimized) => "optimized",
            Self::Ana(AnaState::NonOptimized) => "non-optimized",
            Self::Ana(AnaState::Inaccessible) => "inaccessible",
            Self::Ana(AnaState::PersistentLoss) => "persistently lost",
            Self::Ana(AnaState::Change) => "changing",
            Self::Unattached => "without the volume attached",
            Self::Disagrees => "telling the volume otherwise than the paths that serve it",
            Self::Unreachable => "unreachable",
        })
    }
}

/// How the paths that serve changed with one state.
pub(crate) struct Turned {
    pub was: Access,
    pub started: Vec<usize>,
    pub stopped: Vec<usize>,
}

/// The state of every path of one volume. A path serves when it is optimized,
/// or non-optimized while no path is optimized.
pub(crate) struct Paths {
    /// Whether the target reports asymmetric access; a target that does not
    /// serves from every path, always.
    pub ana: bool,
    /// The target's transition time, never shorter than a command's timeout.
    pub transition: Duration,
    states: Mutex<Vec<Access>>,
    turned: Condvar,
    serving: Vec<AtomicBool>,
    /// How many I/O controllers are up on each path.
    pub hosted: Vec<AtomicUsize>,
    /// The paths to read again at once, after a refusal for their sake.
    pub reread: Vec<AtomicBool>,
    unchecked: Vec<AtomicBool>,
    /// The paths whose namespace is to be looked for again, not only its
    /// group's state, after a command found it missing there.
    pub relook: Vec<AtomicBool>,
    /// The paths whose watcher is to take over at once: a controller left
    /// them, or could not be set up there. A path left by a controller that
    /// was lost waits for that controller to come back first.
    pub handover: Vec<AtomicBool>,
    changes: AtomicU64,
    own_counts: Mutex<Option<bool>>,
    tickets: AtomicU64,
    applied: Vec<AtomicU64>,
    unserved_since: Mutex<Option<Instant>>,
    served_at: Mutex<Option<Instant>>,
}

impl Paths {
    pub fn new(ana: bool, transition: Duration, states: Vec<Access>) -> Self {
        let n = states.len();
        let paths = Self {
            ana,
            transition,
            states: Mutex::new(Vec::new()),
            turned: Condvar::new(),
            serving: (0..n).map(|_| AtomicBool::new(false)).collect(),
            hosted: (0..n).map(|_| AtomicUsize::new(0)).collect(),
            reread: (0..n).map(|_| AtomicBool::new(false)).collect(),
            unchecked: (0..n).map(|_| AtomicBool::new(false)).collect(),
            relook: (0..n).map(|_| AtomicBool::new(false)).collect(),
            handover: (0..n).map(|_| AtomicBool::new(false)).collect(),
            changes: AtomicU64::new(0),
            own_counts: Mutex::new(None),
            tickets: AtomicU64::new(0),
            applied: (0..n).map(|_| AtomicU64::new(0)).collect(),
            unserved_since: Mutex::new(None),
            served_at: Mutex::new(None),
        };
        let states = match ana {
            true => states,
            false => vec![Access::Ana(AnaState::Optimized); n],
        };
        *lock(&paths.states) = states;
        paths.recount(&lock(&paths.states));
        paths
    }

    pub fn len(&self) -> usize {
        self.serving.len()
    }

    pub fn serves(&self, path: usize) -> bool {
        self.serving
            .get(path)
            .is_some_and(|s| s.load(Ordering::SeqCst))
    }

    pub fn any_serves(&self) -> bool {
        self.serving.iter().any(|s| s.load(Ordering::SeqCst))
    }

    pub fn state(&self, path: usize) -> Access {
        lock(&self.states)[path]
    }

    pub fn states(&self) -> Vec<Access> {
        lock(&self.states).clone()
    }

    /// Whether `path` started serving since the volume's size and block were
    /// last asked for through it; asking is then up to the caller.
    pub fn to_check(&self, path: usize) -> bool {
        self.serves(path) && self.unchecked[path].swap(false, Ordering::SeqCst)
    }

    /// How many times any path's state has changed.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    /// Since when no path has served while some path that answers says the
    /// volume is inaccessible or changing there, on a target with asymmetric
    /// access: a change may be under way then, which the target says ends
    /// within its transition time. When no path answers at all, nothing says
    /// so.
    pub fn unserved_since(&self) -> Option<Instant> {
        *lock(&self.unserved_since)
    }

    /// When a path last started serving.
    pub fn served_at(&self) -> Option<Instant> {
        *lock(&self.served_at)
    }

    /// How often the paths are read while none serves: a tenth of the
    /// transition time, between a tenth of a second and a keep-alive.
    pub fn unserved_every(&self, keep_alive: Duration) -> Duration {
        (self.transition / 10).clamp(Duration::from_millis(100), keep_alive)
    }

    fn recount(&self, states: &[Access]) -> (Vec<usize>, Vec<usize>) {
        let best = states.iter().filter_map(|a| a.rank()).min();
        let (mut started, mut stopped) = (Vec::new(), Vec::new());
        for (path, access) in states.iter().enumerate() {
            let now = best.is_some() && access.rank() == best;
            match (self.serving[path].swap(now, Ordering::SeqCst), now) {
                (false, true) => {
                    self.unchecked[path].store(true, Ordering::SeqCst);
                    started.push(path);
                }
                (true, false) => stopped.push(path),
                _ => {}
            }
        }
        if !started.is_empty() {
            *lock(&self.served_at) = Some(Instant::now());
        }
        let unserved = self.ana
            && best.is_none()
            && states
                .iter()
                .any(|a| matches!(a, Access::Ana(AnaState::Change | AnaState::Inaccessible)));
        let mut since = lock(&self.unserved_since);
        *since = match (unserved, *since) {
            (true, None) => Some(Instant::now()),
            (true, kept) => kept,
            (false, _) => None,
        };
        (started, stopped)
    }

    /// Whether the target keeps a change count per ANA group, as far as its
    /// logs have shown: once one does, it is taken to for good.
    pub fn own_counts(&self) -> Option<bool> {
        *lock(&self.own_counts)
    }

    pub fn set_own_counts(&self, own: bool) {
        let mut known = lock(&self.own_counts);
        if *known != Some(true) {
            *known = Some(own);
        }
    }

    /// A ticket for something about to be learnt of a path, taken before it
    /// is asked: what is learnt later holds over what was asked earlier.
    pub fn ticket(&self) -> u64 {
        self.tickets.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Takes what a path's target said of it, asked with `ticket`; `None` when
    /// that is what it was, or when something asked later was taken already.
    pub fn observe(&self, path: usize, access: Access, ticket: u64) -> Option<Turned> {
        if !self.ana {
            return None;
        }
        let mut states = lock(&self.states);
        if ticket <= self.applied[path].load(Ordering::SeqCst) {
            return None;
        }
        self.applied[path].store(ticket, Ordering::SeqCst);
        let was = std::mem::replace(&mut states[path], access);
        if was == access {
            return None;
        }
        let (started, stopped) = self.recount(&states);
        self.changes.fetch_add(1, Ordering::SeqCst);
        drop(states);
        self.turned.notify_all();
        Some(Turned {
            was,
            started,
            stopped,
        })
    }

    /// Wakes whoever waits for a path to serve, as when the volume closes.
    pub fn stir(&self) {
        self.turned.notify_all();
    }

    /// Waits until some path serves or `until`, whichever comes first, or
    /// `stop` says to stop.
    pub fn wait_serving(&self, until: Instant, stop: impl Fn() -> bool) -> bool {
        let mut states = lock(&self.states);
        loop {
            if self.any_serves() {
                return true;
            }
            let now = Instant::now();
            if now >= until || stop() {
                return false;
            }
            states = self
                .turned
                .wait_timeout(states, (until - now).min(Duration::from_millis(50)))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    /// The path an I/O controller that was on `from` goes to next: on a target
    /// without asymmetric access the next path, as always; otherwise the
    /// serving path with the fewest controllers, the nearest after `from`
    /// among equals; none while no path serves. A path no controller could be
    /// set up on is unreachable, and serves no more until it is read again.
    pub fn next(&self, from: usize, avoid: Option<usize>) -> Option<usize> {
        let n = self.len();
        if !self.ana {
            return Some(from % n);
        }
        (0..n)
            .map(|i| (from + i) % n)
            .filter(|&p| self.serves(p))
            .min_by_key(|&p| (Some(p) == avoid, self.hosted[p].load(Ordering::SeqCst)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTIMIZED: Access = Access::Ana(AnaState::Optimized);
    const NON_OPTIMIZED: Access = Access::Ana(AnaState::NonOptimized);
    const INACCESSIBLE: Access = Access::Ana(AnaState::Inaccessible);
    const CHANGE: Access = Access::Ana(AnaState::Change);

    fn paths(states: Vec<Access>) -> Paths {
        Paths::new(true, Duration::from_secs(1), states)
    }

    #[test]
    fn optimized_paths_serve_and_non_optimized_ones_only_while_none_is() {
        let p = paths(vec![NON_OPTIMIZED, OPTIMIZED, INACCESSIBLE]);
        assert_eq!(
            (p.serves(0), p.serves(1), p.serves(2)),
            (false, true, false)
        );
        let turned = p.observe(1, INACCESSIBLE, p.ticket()).expect("a change");
        assert_eq!((turned.started, turned.stopped), (vec![0], vec![1]));
        assert!(p.serves(0));
        assert!(p.observe(1, INACCESSIBLE, p.ticket()).is_none());
    }

    #[test]
    fn a_target_without_asymmetric_access_serves_from_every_path_whatever_is_said() {
        let p = Paths::new(false, Duration::from_secs(1), vec![Access::Unread; 3]);
        assert!((0..3).all(|i| p.serves(i)));
        assert!(p.observe(1, INACCESSIBLE, p.ticket()).is_none());
        assert!(p.serves(1));
        assert_eq!(p.next(4, None), Some(1));
    }

    #[test]
    fn a_time_with_no_path_serving_is_timed_from_its_start() {
        let p = paths(vec![OPTIMIZED, INACCESSIBLE]);
        assert!(p.unserved_since().is_none());
        p.observe(0, CHANGE, p.ticket());
        let since = p.unserved_since().expect("unserved");
        p.observe(1, CHANGE, p.ticket());
        assert_eq!(p.unserved_since(), Some(since));
        p.observe(1, OPTIMIZED, p.ticket());
        assert!(p.unserved_since().is_none());
    }

    #[test]
    fn what_was_asked_earlier_never_overrides_what_was_asked_later() {
        let p = paths(vec![OPTIMIZED, OPTIMIZED]);
        let earlier = p.ticket();
        let later = p.ticket();
        assert!(p.observe(0, INACCESSIBLE, later).is_some());
        assert!(p.observe(0, OPTIMIZED, earlier).is_none());
        assert_eq!(p.state(0), INACCESSIBLE);
    }

    #[test]
    fn a_controller_goes_to_the_serving_path_with_the_fewest_controllers() {
        let p = paths(vec![OPTIMIZED, INACCESSIBLE, OPTIMIZED]);
        p.hosted[0].store(2, Ordering::SeqCst);
        assert_eq!(p.next(0, None), Some(2));
        p.hosted[2].store(2, Ordering::SeqCst);
        assert_eq!(p.next(1, None), Some(2));
        p.observe(0, INACCESSIBLE, p.ticket());
        p.observe(2, CHANGE, p.ticket());
        assert_eq!(p.next(0, None), None);
    }
}
