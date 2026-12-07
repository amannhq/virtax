use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Notify;

pub const KILLED: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Children {
    watched: Mutex<HashMap<i32, Option<i32>>>,
    spawning: Mutex<()>,
    changed: Notify,
    handed: AtomicBool,
}

fn refused() -> std::io::Error {
    std::io::Error::other("init's library has handed off and starts nothing more")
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
            let _spawning = self.spawning.lock().unwrap_or_else(PoisonError::into_inner);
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
        let _spawning = self.spawning.lock().unwrap_or_else(PoisonError::into_inner);
        if self.handed() {
            return Err(refused());
        }
        let (pid, started) = start()?;
        let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        if self.handed() {
            // SAFETY: kill takes plain numbers; the child is not reaped, so its pid is still its own.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            tracing::warn!(
                pid,
                "a child that started as init's library handed off is ended"
            );
            return Err(refused());
        }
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

    pub fn handed(&self) -> bool {
        self.handed.load(Ordering::SeqCst)
    }

    pub fn hand_off(&self) -> HashMap<i32, Option<i32>> {
        let watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        self.handed.store(true, Ordering::SeqCst);
        watched.clone()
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
