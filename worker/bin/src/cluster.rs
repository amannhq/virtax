use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tokio::sync::watch;
use virtax_cluster::Usage;

use crate::names::NodeName;
use crate::reported::{self, Reporting};
use crate::state::{AnyLayer, Change, Placed, Refused, State};

pub trait Cluster: Send + Sync + 'static {
    fn node(&self) -> &NodeName;

    fn state(&self) -> State;

    /// The state as the cluster has agreed it, without this node's own
    /// reports that are still on their way. What another program is told
    /// to rely on, such as a point the storage server is to keep, is taken
    /// from it.
    fn agreed(&self) -> State {
        self.state()
    }

    fn changes(&self) -> watch::Receiver<u64>;

    fn position(&self) -> u64;

    fn register(&self, change: Change);

    fn decide(&self, change: Change) -> impl Future<Output = Result<(), String>> + Send;

    fn grant(&self, layer: &AnyLayer) -> impl Future<Output = Result<Placed, Refused>> + Send;

    fn usage(&self, usage: Usage) -> impl Future<Output = ()> + Send;

    fn routes(&self, _tap: &dyn Fn(&str, &str) -> String) -> Option<virtax_network::Routes> {
        None
    }

    fn directory(&self) -> crate::dns::Directory {
        crate::dns::Directory::default()
    }

    /// The machine placed on this node that has `address` on one of its nets.
    fn placed_at(&self, _address: &str) -> Option<virtax_cluster::proto::Placed> {
        None
    }

    /// The value of the secret `name` of the store `store`, when it exists.
    fn secret(&self, _store: &str, _name: &str) -> Option<Vec<u8>> {
        None
    }

    fn worker_at(&self, _worker: &NodeName) -> Option<std::net::Ipv4Addr> {
        None
    }

    fn peer(&self, _worker: &NodeName) -> Option<crate::peers::Client> {
        None
    }
}

pub struct Local {
    node: NodeName,
    path: PathBuf,
    state: Mutex<State>,
    changed: watch::Sender<u64>,
    usage: Mutex<Option<Usage>>,
}

impl Local {
    pub fn open(
        node: NodeName,
        path: PathBuf,
        empty: impl FnOnce() -> State,
    ) -> anyhow::Result<Self> {
        let state = match path.exists() {
            true => serde_json::from_slice(&std::fs::read(&path)?)?,
            false => empty(),
        };
        store(&state, &path)?;
        Ok(Self {
            node,
            path,
            state: Mutex::new(state),
            changed: watch::Sender::new(0),
            usage: Mutex::new(None),
        })
    }

    pub fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> anyhow::Result<T> {
        let mut state = self.state.lock().expect("the state is not poisoned");
        let mut changed = state.clone();
        let answer = change(&mut changed);
        if changed != *state {
            store(&changed, &self.path)?;
            *state = changed;
            drop(state);
            self.changed.send_modify(|generation| *generation += 1);
        }
        Ok(answer)
    }

    pub fn latest_usage(&self) -> Option<Usage> {
        *self.usage.lock().expect("the usage is not poisoned")
    }
}

fn proposing(reporting: &Reporting) {
    match reporting {
        Reporting::Reported(reported) => tracing::debug!(?reported, "proposed"),
        Reporting::Lacking(what) => {
            tracing::debug!(
                what,
                "the cluster has no change for this; kept by the stand-in alone"
            )
        }
        Reporting::Unreported => {}
    }
}

fn store(state: &State, path: &Path) -> anyhow::Result<()> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let temporary = PathBuf::from(format!("{}.new", path.display()));
    std::fs::write(&temporary, serde_json::to_vec_pretty(state)?)?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

impl Cluster for Local {
    fn node(&self) -> &NodeName {
        &self.node
    }

    fn state(&self) -> State {
        self.state
            .lock()
            .expect("the state is not poisoned")
            .clone()
    }

    fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn position(&self) -> u64 {
        *self.changed.borrow()
    }

    fn register(&self, change: Change) {
        proposing(&reported::reporting(&change));
        match self.change(|state| state.apply(&change)) {
            Ok(Ok(())) => tracing::info!(?change, "registered"),
            Ok(Err(refused)) => {
                tracing::warn!(?change, %refused, "the cluster turned a change down")
            }
            Err(error) => tracing::error!(?change, "cannot keep the state: {error:#}"),
        }
    }

    async fn decide(&self, change: Change) -> Result<(), String> {
        proposing(&reported::reporting(&change));
        match self.change(|state| state.apply(&change)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(refused)) => Err(refused.to_string()),
            Err(error) => Err(format!("cannot keep the state: {error:#}")),
        }
    }

    async fn grant(&self, layer: &AnyLayer) -> Result<Placed, Refused> {
        let node = self.node.clone();
        let placed = self
            .change(|state| state.grant(layer, &node))
            .map_err(|error| Refused::Wrong(format!("cannot keep the state: {error:#}")))??;
        proposing(&reported::granted(&placed, layer));
        Ok(placed)
    }

    async fn usage(&self, usage: Usage) {
        tracing::debug!(?usage, "usage");
        *self.usage.lock().expect("the usage is not poisoned") = Some(usage);
    }
}
