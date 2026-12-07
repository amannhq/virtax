use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, TryLockError};
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Notify;

pub const KILLED: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Children {
    watched: Mutex<HashMap<i32, Option<i32>>>,
    changed: Notify,
    handed: AtomicBool,
}

impl Children {
    pub fn start(adopted: impl IntoIterator<Item = (i32, Option<i32>)>) -> Arc<Self> {
        let children = Arc::new(Self {
            watched: Mutex::new(adopted.into_iter().collect()),
            ..Self::default()
        });
        let reaping = Arc::clone(&children);
        tokio::spawn(async move {
            let mut ended = match signal(SignalKind::child()) {
                Ok(ended) => ended,
                Err(error) => {
                    tracing::error!(%error, "cannot learn when children end");
                    return;
                }
            };
            loop {
                reaping.reap();
                if ended.recv().await.is_none() {
                    return;
                }
            }
        });
        children
    }

    fn reap(&self) {
        loop {
            let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
            if self.handed.load(Ordering::SeqCst) {
                return;
            }
            let mut status = 0;
            // SAFETY: waitpid on any child, without waiting, into a local.
            let pid = unsafe { libc::waitpid(-1, &raw mut status, libc::WNOHANG) };
            if pid <= 0 {
                return;
            }
            if let Some(ended) = watched.get_mut(&pid) {
                *ended = Some(status);
                self.changed.notify_waiters();
            }
        }
    }

    pub fn spawn<T>(
        &self,
        start: impl FnOnce() -> std::io::Result<(i32, T)>,
    ) -> std::io::Result<(i32, T)> {
        let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        if self.handed.load(Ordering::SeqCst) {
            return Err(std::io::Error::other(
                "init's library has handed off and starts nothing more",
            ));
        }
        let (pid, started) = start()?;
        watched.insert(pid, None);
        Ok((pid, started))
    }

    pub fn adopt(&self, pid: i32, ended: Option<i32>) {
        {
            let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
            let known = watched.entry(pid).or_insert(None);
            if ended.is_some() {
                *known = ended;
            }
        }
        self.changed.notify_waiters();
    }

    pub async fn hand_off(&self, until: tokio::time::Instant) -> Option<HashMap<i32, Option<i32>>> {
        self.handed.store(true, Ordering::SeqCst);
        loop {
            match self.watched.try_lock() {
                Ok(watched) => return Some(watched.clone()),
                Err(TryLockError::Poisoned(poisoned)) => {
                    return Some(poisoned.into_inner().clone());
                }
                Err(TryLockError::WouldBlock) if tokio::time::Instant::now() < until => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(TryLockError::WouldBlock) => return None,
            }
        }
    }

    pub async fn wait(&self, pid: i32) -> i32 {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let ended = self
                .watched
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&pid)
                .copied()
                .flatten();
            match ended {
                Some(status) => return status,
                None => changed.await,
            }
        }
    }
}
