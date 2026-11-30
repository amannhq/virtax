use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::watch;

use crate::names::NodeName;
use crate::record::{Change, Record};

pub struct Cluster {
    pub node: NodeName,
    path: PathBuf,
    record: Mutex<Record>,
    changed: watch::Sender<u64>,
}

#[derive(Debug, thiserror::Error)]
#[error("waited {0:?} for {1}")]
pub struct TimedOut(Duration, String);

impl Cluster {
    pub fn new(node: NodeName, path: PathBuf, record: Record) -> anyhow::Result<Self> {
        record.store(&path)?;
        Ok(Self {
            node,
            path,
            record: Mutex::new(record),
            changed: watch::Sender::new(0),
        })
    }

    pub fn read<T>(&self, look: impl FnOnce(&Record) -> T) -> T {
        look(&self.record.lock().expect("the record is not poisoned"))
    }

    pub fn change<T>(&self, change: impl FnOnce(&mut Record) -> T) -> anyhow::Result<T> {
        let mut record = self.record.lock().expect("the record is not poisoned");
        let mut changed = record.clone();
        let answer = change(&mut changed);
        if changed != *record {
            changed.store(&self.path)?;
            *record = changed;
            drop(record);
            self.changed.send_modify(|generation| *generation += 1);
        }
        Ok(answer)
    }

    pub fn told(&self, change: &Change) {
        let node = self.node.clone();
        match self.change(|record| record.told(change, &node)) {
            Ok(Ok(())) => tracing::info!(?change, "told"),
            Ok(Err(refused)) => {
                tracing::warn!(?change, %refused, "told of something the record lacks")
            }
            Err(error) => tracing::error!(?change, "cannot store the record: {error:#}"),
        }
    }

    pub async fn until<T>(
        &self,
        patience: Duration,
        what: &str,
        mut done: impl FnMut(&Record) -> Option<T>,
    ) -> Result<T, TimedOut> {
        let mut changes = self.changed.subscribe();
        let waiting = async {
            loop {
                changes.mark_unchanged();
                if let Some(answer) = self.read(&mut done) {
                    return answer;
                }
                if changes.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        };
        tokio::time::timeout(patience, waiting)
            .await
            .map_err(|_| TimedOut(patience, what.to_owned()))
    }
}
