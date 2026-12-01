use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Notify;

#[derive(Default)]
pub struct Children {
    watched: Mutex<HashMap<i32, Option<i32>>>,
    changed: Notify,
}

impl Children {
    pub fn start() -> Arc<Self> {
        let children = Arc::new(Self::default());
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
            let mut status = 0;
            // SAFETY: waitpid on any child, without waiting, into a local.
            let pid = unsafe { libc::waitpid(-1, &raw mut status, libc::WNOHANG) };
            if pid <= 0 {
                return;
            }
            let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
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
        let (pid, started) = start()?;
        watched.insert(pid, None);
        Ok((pid, started))
    }

    pub fn adopt(&self, pid: i32, ended: Option<i32>) {
        self.watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(pid, ended);
        self.changed.notify_waiters();
    }

    pub fn ended(&self, pid: i32) -> Option<i32> {
        self.watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&pid)
            .copied()
            .flatten()
    }

    pub async fn wait(&self, pid: i32) -> i32 {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let ended = {
                let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
                match watched.get(&pid).copied().flatten() {
                    Some(status) => {
                        watched.remove(&pid);
                        Some(status)
                    }
                    None => None,
                }
            };
            match ended {
                Some(status) => return status,
                None => changed.await,
            }
        }
    }
}
