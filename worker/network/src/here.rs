use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use aya::maps::{HashMap as Table, Map, MapData, MapError};
use tracing::{debug, warn};
use virtax_network_maps::{Address, names, node};

use crate::Error;
use crate::netlink::{AddressChanges, Netlink};

/// The map of the cluster's nodes and of this host's own addresses, as the
/// packet programs read it: one lookup says whether an address is a node's,
/// this host's, or neither. The nodes come from the routes, this host's
/// addresses from the kernel.
pub(crate) struct Nodes {
    map: Table<MapData, Address, u8>,
    nodes: HashSet<Address>,
    here: HashSet<Address>,
}

fn failed(source: MapError) -> Error {
    Error::Map {
        name: names::NODES,
        source,
    }
}

impl Nodes {
    /// The pinned map at `pin`, its nodes as it holds them, with this host's
    /// addresses made `here`.
    pub(crate) fn open(pin: &Path, here: &BTreeSet<Ipv4Addr>) -> Result<Self, Error> {
        let data = MapData::from_pin(pin).map_err(failed)?;
        let map: Table<MapData, Address, u8> =
            Table::try_from(Map::from_map_data(data).map_err(failed)?).map_err(failed)?;
        let nodes = map
            .iter()
            .filter_map(Result::ok)
            .filter(|(_, kind)| kind & node::NODE != 0)
            .map(|(address, _)| address)
            .collect();
        let mut opened = Self {
            map,
            nodes,
            here: HashSet::new(),
        };
        opened.here(here)?;
        Ok(opened)
    }

    pub(crate) fn nodes(&mut self, nodes: HashSet<Address>) -> Result<(), Error> {
        self.nodes = nodes;
        self.bring()
    }

    pub(crate) fn here(&mut self, here: &BTreeSet<Ipv4Addr>) -> Result<(), Error> {
        self.here = here.iter().map(Ipv4Addr::octets).collect();
        self.bring()
    }

    fn bring(&mut self) -> Result<(), Error> {
        let mut wanted: HashMap<Address, u8> = HashMap::new();
        for address in &self.nodes {
            *wanted.entry(*address).or_default() |= node::NODE;
        }
        for address in &self.here {
            *wanted.entry(*address).or_default() |= node::HERE;
        }
        let current: HashMap<Address, u8> =
            self.map.iter().collect::<Result<_, _>>().map_err(failed)?;
        for (address, kind) in &wanted {
            if current.get(address) != Some(kind) {
                self.map.insert(address, kind, 0).map_err(failed)?;
            }
        }
        for address in current
            .keys()
            .filter(|address| !wanted.contains_key(*address))
        {
            match self.map.remove(address) {
                Ok(()) | Err(MapError::KeyNotFound) => {}
                Err(source) => return Err(failed(source)),
            }
        }
        Ok(())
    }
}

pub(crate) fn lock(nodes: &Mutex<Nodes>) -> MutexGuard<'_, Nodes> {
    nodes.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps this host's addresses in [`Nodes`] as the kernel changes them,
/// until dropped.
pub(crate) struct Watch {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    pub(crate) fn start(nodes: Arc<Mutex<Nodes>>, mut changes: AddressChanges) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("host addresses".to_owned())
            .spawn(move || {
                let mut netlink = None;
                while !stopping.load(Ordering::Relaxed) {
                    if !changes.changed() {
                        continue;
                    }
                    let read = match netlink.as_mut() {
                        Some(netlink) => Netlink::every_address(netlink),
                        None => Netlink::open().and_then(|mut opened| {
                            let read = opened.every_address();
                            netlink = Some(opened);
                            read
                        }),
                    };
                    let here = match read {
                        Ok(here) => here,
                        Err(error) => {
                            warn!(%error, "the host's addresses changed and could not be read: the last ones are kept");
                            netlink = None;
                            continue;
                        }
                    };
                    let brought = lock(&nodes).here(&here);
                    match brought {
                        Ok(()) => debug!(addresses = here.len(), "the host's addresses are kept from the machines"),
                        Err(error) => warn!(%error, "the host's addresses could not be brought to the packet programs"),
                    }
                }
            })
            .ok();
        if thread.is_none() {
            warn!(
                "no thread could be started to follow the host's addresses: only those it had when the network opened are kept from the machines"
            );
        }
        Self { stop, thread }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
