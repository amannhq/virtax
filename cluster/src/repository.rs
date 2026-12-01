use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tokio::sync::broadcast;
use tokio_stream::Stream;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;

use crate::proto::{Change, State};
use crate::raft::Shared;
use crate::{Agreed, Position, apply};

pub struct Repository {
    shared: Option<Arc<Shared>>,
    overrides: Mutex<Vec<Change>>,
}

impl Repository {
    pub(crate) fn new(shared: Option<Arc<Shared>>) -> Self {
        Self {
            shared,
            overrides: Mutex::new(Vec::new()),
        }
    }

    pub fn register(&self, change: Change) {
        if let Ok(mut overrides) = self.overrides.lock() {
            overrides.push(change);
        }
    }

    pub fn forget(&self, change: &Change) {
        if let Ok(mut overrides) = self.overrides.lock() {
            overrides.retain(|registered| registered != change);
        }
    }

    pub fn agreed(&self) -> (Position, Arc<State>) {
        self.shared.as_ref().map_or_else(
            || (Position(0), Arc::new(State::default())),
            |shared| {
                let current = shared.current();
                (current.at, current.state)
            },
        )
    }

    pub fn state(&self) -> State {
        let (_, agreed) = self.agreed();
        let mut state = State::clone(&agreed);
        if let Ok(overrides) = self.overrides.lock() {
            for change in overrides.iter() {
                let _ = apply::apply(&mut state, change.clone());
            }
        }
        state
    }

    pub async fn reached(&self, at: Position) {
        if let Some(shared) = &self.shared {
            let mut watch = shared.watch();
            let _ = watch.wait_for(|current| current.at >= at).await;
        }
    }

    pub fn changes(&self) -> Changes {
        Changes(
            self.shared
                .as_ref()
                .map(|shared| BroadcastStream::new(shared.agreed())),
        )
    }

    pub fn subscribe(&self) -> Option<broadcast::Receiver<Agreed>> {
        self.shared.as_ref().map(|shared| shared.agreed())
    }

    /// Follows this node's copy of the agreed state: it moves on with every
    /// change applied and with every snapshot installed, which no agreed
    /// change announces. `None` on a node that keeps no copy.
    pub fn moves(&self) -> Option<Moves> {
        self.shared.as_ref().map(|shared| Moves(shared.watch()))
    }
}

/// This node's copy of the agreed state moving on; see [`Repository::moves`].
pub struct Moves(tokio::sync::watch::Receiver<crate::raft::Current>);

impl Moves {
    /// Waits until the copy has moved on since it was last looked at, and
    /// says where it is now; `None` once the node is gone.
    pub async fn moved(&mut self) -> Option<Position> {
        self.0.changed().await.ok()?;
        Some(self.0.borrow_and_update().at)
    }
}

pub struct Changes(Option<BroadcastStream<Agreed>>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this node fell behind by {0} changes; read the state again")]
pub struct Behind(pub u64);

impl Stream for Changes {
    type Item = Result<Agreed, Behind>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match &mut self.0 {
            None => Poll::Pending,
            Some(stream) => Pin::new(stream).poll_next(context).map(|next| {
                next.map(|item| {
                    item.map_err(|BroadcastStreamRecvError::Lagged(missed)| Behind(missed))
                })
            }),
        }
    }
}

impl Repository {
    pub async fn until<T>(&self, mut found: impl FnMut(&State) -> Option<T>) -> Option<T> {
        let shared = self.shared.as_ref()?;
        let mut watch = shared.watch();
        loop {
            if let Some(found) = found(&watch.borrow_and_update().state) {
                return Some(found);
            }
            watch.changed().await.ok()?;
        }
    }
}
