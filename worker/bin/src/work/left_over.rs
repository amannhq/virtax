//! Regions made here for a coming machine's pages that could not be removed
//! when its attempt was let go, as a chunk was still being written into them:
//! kept in a file beside what the worker holds, so that a worker started again
//! still knows them, and removed as soon as nothing maps them any more, by
//! whichever path the machine comes back, or never comes back, here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::bail;
use serde::{Deserialize, Serialize};

use super::{Cluster, HeldRegion, Processes, Shared, lock};
use crate::memory::Outcome;
use crate::names::{MachineId, MemoryLayerName, RegionName};

/// One region left over, the layer of its own that holds its pages, the
/// layers it lies on, and the attempt of the move it was made for: none in a
/// file of a build before, which kept no layers under it either.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOver {
    pub region: RegionName,
    pub own: MemoryLayerName,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub under: Vec<MemoryLayerName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<String>,
}

impl LeftOver {
    /// Every layer of the region: the ones it lies on and its own.
    pub fn layers(&self) -> impl Iterator<Item = &MemoryLayerName> {
        self.under.iter().chain(std::iter::once(&self.own))
    }
}

/// Every machine's regions left over here.
pub type LeftOvers = BTreeMap<MachineId, Vec<LeftOver>>;

/// The attempts whose regions a test has swept for left-overs right after
/// they are made, before they are among those being received.
#[cfg(test)]
pub static SWEPT_WHEN_MADE: std::sync::Mutex<BTreeSet<String>> =
    std::sync::Mutex::new(BTreeSet::new());

/// Where the regions left over are kept: beside the file of what the worker
/// holds.
pub fn path(held: &Path) -> PathBuf {
    held.with_file_name("left-over.json")
}

/// The regions left over that the file at `path` names; none when there is
/// no file, or one that cannot be read, which is said.
pub fn load(path: &Path) -> LeftOvers {
    let read = match std::fs::read(path) {
        Ok(read) => read,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return LeftOvers::new(),
        Err(error) => {
            tracing::warn!(path = %path.display(), "the regions left over cannot be read: {error}");
            return LeftOvers::new();
        }
    };
    serde_json::from_slice(&read).unwrap_or_else(|error| {
        tracing::warn!(path = %path.display(), "the regions left over cannot be read: {error}");
        LeftOvers::new()
    })
}

fn store(left: &LeftOvers, path: &Path) -> anyhow::Result<()> {
    if left.is_empty() {
        return match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        };
    }
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let temporary = PathBuf::from(format!("{}.new", path.display()));
    std::fs::write(&temporary, serde_json::to_vec_pretty(left)?)?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

/// What became of one region left over when it was asked to go.
enum Removal {
    Removed,
    StillMapped,
    Kept,
}

impl<C: Cluster, P: Processes> Shared<C, P> {
    fn keep_left_over(&self, left: &LeftOvers) {
        if let Err(error) = store(left, &left_over_path(self)) {
            tracing::error!("cannot keep the regions left over: {error:#}");
        }
    }

    /// Keeps `region` of machine `id`'s let-go attempt as left over: it is
    /// removed once nothing maps it any more.
    pub(super) fn leave_over(&self, id: &MachineId, region: &HeldRegion) {
        let attempt = lock(&self.expecting)
            .get(id)
            .map(|expected| expected.attempt.clone());
        let mut left = lock(&self.left_over);
        left.entry(id.clone()).or_default().push(LeftOver {
            region: region.name.clone(),
            own: region.own.clone(),
            under: region.under.clone(),
            attempt,
        });
        self.keep_left_over(&left);
    }

    /// No longer keeps `regions` of machine `id` as left over: the machine
    /// holds them now, having run on what came in them.
    pub(super) fn not_left_over(&self, id: &MachineId, regions: &[HeldRegion]) {
        let mut left = lock(&self.left_over);
        let Some(kept) = left.get_mut(id) else {
            return;
        };
        kept.retain(|region| !regions.iter().any(|held| held.name == region.region));
        if kept.is_empty() {
            left.remove(id);
        }
        self.keep_left_over(&left);
    }

    /// Whether `left` was made for the attempt machine `id` is expected under
    /// now: its pages are coming, so it is no one's left over yet, whatever
    /// maps it so far.
    fn current(&self, id: &MachineId, left: &LeftOver) -> bool {
        left.attempt.as_ref().is_some_and(|attempt| {
            lock(&self.expecting)
                .get(id)
                .is_some_and(|expected| expected.attempt == *attempt)
        })
    }

    /// Removes region `left` of machine `id`, saying how many bytes of its
    /// own its pages held; the host module refuses while anything maps it (a
    /// chunk's write that still goes on through this worker's mapping, or a
    /// vmm).
    fn remove_one(&self, id: &MachineId, left: &LeftOver) -> Removal {
        let bytes = self.parts.memory.held(&left.own).ok();
        match self.parts.memory.remove(&left.region) {
            Ok(Outcome::InUse) => Removal::StillMapped,
            Ok(Outcome::Done) => {
                tracing::info!(%id, region = %left.region, own = %left.own, bytes = ?bytes, "a region left over from an earlier attempt's pages is removed");
                self.give_up_layers_with(
                    &std::iter::once(left.region.clone()).collect(),
                    &left.layers().cloned().collect(),
                );
                Removal::Removed
            }
            Ok(Outcome::Missing) => {
                tracing::info!(%id, region = %left.region, "a region left over from an earlier attempt's pages is not there any more");
                self.give_up_layers_with(
                    &std::iter::once(left.region.clone()).collect(),
                    &left.layers().cloned().collect(),
                );
                Removal::Removed
            }
            Err(error) => {
                tracing::warn!(%id, region = %left.region, "a region left over from an earlier attempt's pages is not removed: {error:#}");
                Removal::Kept
            }
        }
    }

    /// Removes what is left over of regions made for an earlier attempt's
    /// pages of machine `id`; fails while any is still mapped, so that this
    /// attempt makes none under the same memory name over it.
    pub(super) fn remove_left_over(&self, id: &MachineId) -> anyhow::Result<()> {
        // Taken under the lock, removed with it released (a removal frees the
        // region's pages, as long as they are many), and what is kept put
        // back under it: no other task waits on the lock for the module.
        let Some(regions) = lock(&self.left_over).remove(id) else {
            return Ok(());
        };
        let (current, earlier): (Vec<LeftOver>, Vec<LeftOver>) = regions
            .into_iter()
            .partition(|region| self.current(id, region));
        let still: Vec<LeftOver> = earlier
            .into_iter()
            .filter(|region| !matches!(self.remove_one(id, region), Removal::Removed))
            .collect();
        let names = still
            .iter()
            .map(|region| region.region.0.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let any = !still.is_empty();
        let kept: Vec<LeftOver> = current.into_iter().chain(still).collect();
        let mut left = lock(&self.left_over);
        if !kept.is_empty() {
            left.entry(id.clone()).or_default().extend(kept);
        }
        self.keep_left_over(&left);
        if any {
            bail!(
                "regions made for an earlier attempt's pages of machine {id} are still in use ({names}): this attempt's are not made over them"
            );
        }
        Ok(())
    }

    /// Removes every region left over that nothing maps any more, of every
    /// machine: what the machine does since is not asked. A region a machine
    /// here holds, or one made for a machine on its way here, is never
    /// removed, even when it was left over under the same name once (the
    /// module names regions afresh only while it stays loaded); nor is one
    /// made for the attempt its machine is expected under now, which may not
    /// be among those received yet. Nothing is done while the regions being
    /// received cannot be looked at at once.
    pub(super) fn sweep_left_over(&self) {
        if lock(&self.left_over).is_empty() {
            return;
        }
        let Ok(receiving) = self.receiving.try_lock() else {
            return;
        };
        let mut ours: BTreeSet<RegionName> = receiving
            .values()
            .flat_map(|received| received.regions.iter().map(|region| region.name.clone()))
            .collect();
        drop(receiving);
        ours.extend(
            lock(&self.held)
                .0
                .values()
                .flat_map(|machine| machine.regions.iter().map(|region| region.name.clone())),
        );
        // Decided under the lock, removed with it released (a removal frees
        // the region's pages, as long as they are many), and written under it
        // again: no other task waits on the lock for the module.
        let listed: Vec<(MachineId, LeftOver)> = lock(&self.left_over)
            .iter()
            .flat_map(|(id, regions)| regions.iter().map(|region| (id.clone(), region.clone())))
            .collect();
        let removed: Vec<(MachineId, RegionName)> = listed
            .into_iter()
            .filter(|(id, region)| !ours.contains(&region.region) && !self.current(id, region))
            .filter(|(id, region)| matches!(self.remove_one(id, region), Removal::Removed))
            .map(|(id, region)| (id, region.region))
            .collect();
        if removed.is_empty() {
            return;
        }
        let mut left = lock(&self.left_over);
        for (id, region) in &removed {
            if let Some(regions) = left.get_mut(id) {
                regions.retain(|kept| kept.region != *region);
            }
        }
        left.retain(|_, regions| !regions.is_empty());
        self.keep_left_over(&left);
    }
}

fn left_over_path<C: Cluster, P: Processes>(shared: &Shared<C, P>) -> PathBuf {
    path(&shared.parts.paths.held)
}
