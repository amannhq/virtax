//! Regions made here for a coming machine's pages that could not be removed
//! when its attempt was let go, as a chunk was still being written into them:
//! kept in a file beside what the worker holds, so that a worker started again
//! still knows them, and removed as soon as nothing maps them any more, by
//! whichever path the machine comes back, or never comes back, here.
//!
//! The layers of memory under such a region, and under any region made for a
//! machine that did not come to run here, are given up with it, except while
//! the machine is still this worker's to run without having run here yet
//! (placed here, on its way here or expected here): the worker it comes from
//! may send it again over those layers. Those are kept in the same file under
//! the machine's name, with why, and given up as soon as the machine runs here
//! (its own regions then hold them), or is placed elsewhere, stops or is gone.
//! Nothing is given up while this worker does not follow the cluster.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::bail;
use serde::{Deserialize, Serialize};

use super::{Cluster, HeldRegion, Processes, Shared, lock};
use crate::memory::Outcome;
use crate::names::{MachineId, MemoryLayerName, RegionName};

/// One region left over, the layer of its own that holds its pages, the
/// layers it lies on, and the attempt of the move it was made for: none in a
/// file of a build before, which kept no layers under it either. Once the
/// region is removed while its machine is still this worker's to run, it is
/// kept with why (`kept`): the region and its own layer are gone from the host
/// module, and the layers it lay on (`under`) are kept for the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOver {
    pub region: RegionName,
    pub own: MemoryLayerName,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub under: Vec<MemoryLayerName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
}

impl LeftOver {
    /// Every layer of the region: the ones it lies on and its own.
    pub fn layers(&self) -> impl Iterator<Item = &MemoryLayerName> {
        self.under.iter().chain(std::iter::once(&self.own))
    }
}

/// Every machine's regions left over here.
pub type LeftOvers = BTreeMap<MachineId, Vec<LeftOver>>;

/// Entries of the file, each with its machine.
type Listed = Vec<(MachineId, LeftOver)>;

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

/// The region name of an entry that keeps layers brought for a machine
/// before any region was made over them: no region has it.
const BROUGHT: &str = "brought";

/// What became of one region left over when it was asked to go: removed and
/// its layers given up; removed and its layers kept for its machine (the
/// entry to keep); still mapped; or not removed.
enum Removal {
    Removed,
    KeptFor(LeftOver),
    StillMapped,
    Kept,
}

impl<C: Cluster, P: Processes> Shared<C, P> {
    pub(super) fn keep_left_over(&self, left: &LeftOvers) {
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
            kept: None,
        });
        self.keep_left_over(&left);
    }

    /// Adds `kept` to what is kept for machine `id`, each region once: a
    /// region may be found removed by more than one path.
    pub(super) fn add_kept(&self, id: &MachineId, kept: Vec<LeftOver>) {
        if kept.is_empty() {
            return;
        }
        let mut left = lock(&self.left_over);
        let entries = left.entry(id.clone()).or_default();
        for entry in kept {
            if !entries.iter().any(|known| {
                known.kept.is_some() && known.region == entry.region && known.under == entry.under
            }) {
                entries.push(entry);
            }
        }
        self.keep_left_over(&left);
    }

    /// Why the layers under a region removed for machine `id` are kept for
    /// it, read from the cluster's state and what this worker expects: while
    /// it is still this worker's to run without having run here yet. None
    /// when they may be given up; and nothing is given up while this worker
    /// does not follow the cluster.
    pub(super) fn kept_for(&self, id: &MachineId) -> Option<String> {
        if !self.parts.cluster.follows_now() {
            return Some("this worker does not follow the cluster yet".into());
        }
        if lock(&self.expecting).contains_key(id) {
            return Some("it is expected here".into());
        }
        let state = self.parts.cluster.state();
        let node = self.node();
        let machine = state.machines.get(id)?;
        if machine.moving.as_ref() == Some(&node) {
            return Some("it is on its way here".into());
        }
        let runs_here = lock(&self.held)
            .0
            .get(id)
            .is_some_and(|held| !held.regions.is_empty());
        (machine.on.as_ref() == Some(&node)
            && matches!(
                machine.phase,
                crate::state::Phase::Running | crate::state::Phase::Paused
            )
            && !runs_here)
            .then(|| "it is placed here and has not run here yet".into())
    }

    /// Why layers kept for machine `id` are given up now, said with them.
    fn given_up_because(&self, id: &MachineId) -> &'static str {
        let state = self.parts.cluster.state();
        let node = self.node();
        let runs_here = lock(&self.held)
            .0
            .get(id)
            .is_some_and(|held| !held.regions.is_empty());
        match state.machines.get(id) {
            None => "it is gone",
            Some(_) if runs_here => "it runs here, and its own regions hold what it uses",
            Some(machine) if machine.on.as_ref() != Some(&node) => "it is placed elsewhere",
            Some(machine) if machine.phase == crate::state::Phase::Stopped => "it is stopped",
            Some(_) => "it is no longer coming to run here",
        }
    }

    /// After region `left` of machine `id` is removed from the host module
    /// (or found gone): its layers are given up, or, while the machine is
    /// still this worker's to run (`kept_for`), kept for it: the entry to
    /// keep in the file, said in the log.
    pub(super) fn give_up_or_keep(&self, id: &MachineId, left: &LeftOver) -> Option<LeftOver> {
        if let Some(reason) = self.kept_for(id).filter(|_| !left.under.is_empty()) {
            tracing::info!(%id, region = %left.region, layers = ?left.under, %reason, "the region is removed, and the layers of memory under it are kept for the machine");
            return Some(LeftOver {
                kept: Some(reason),
                ..left.clone()
            });
        }
        self.give_up_layers_with(
            &std::iter::once(left.region.clone()).collect(),
            &left.layers().cloned().collect(),
        );
        None
    }

    /// Keeps `layers`, brought here for machine `id`'s pages before any
    /// region was made over them, for the machine while it is still this
    /// worker's to run (`kept_for`), else gives them up.
    pub(super) fn give_up_or_keep_brought(
        &self,
        id: &MachineId,
        layers: &BTreeSet<MemoryLayerName>,
    ) {
        if layers.is_empty() {
            return;
        }
        let Some(reason) = self.kept_for(id) else {
            self.give_up_layers_with(&BTreeSet::new(), layers);
            return;
        };
        tracing::info!(%id, layers = ?layers, %reason, "the layers of memory brought for the machine are kept for it");
        self.add_kept(
            id,
            vec![LeftOver {
                region: RegionName::from(BROUGHT),
                own: MemoryLayerName::from(BROUGHT),
                under: layers.iter().cloned().collect(),
                attempt: None,
                kept: Some(reason),
            }],
        );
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
                self.give_up_or_keep(id, left)
                    .map_or(Removal::Removed, Removal::KeptFor)
            }
            Ok(Outcome::Missing) => {
                tracing::info!(%id, region = %left.region, "a region left over from an earlier attempt's pages is not there any more");
                self.give_up_or_keep(id, left)
                    .map_or(Removal::Removed, Removal::KeptFor)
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
        // Layers kept for the machine stay kept: this attempt may lie over
        // them.
        let (layers_kept, regions): (Vec<LeftOver>, Vec<LeftOver>) =
            regions.into_iter().partition(|left| left.kept.is_some());
        let (current, earlier): (Vec<LeftOver>, Vec<LeftOver>) = regions
            .into_iter()
            .partition(|region| self.current(id, region));
        let mut still = Vec::new();
        let mut kept_now = Vec::new();
        for region in earlier {
            match self.remove_one(id, &region) {
                Removal::Removed => {}
                Removal::KeptFor(kept) => kept_now.push(kept),
                Removal::StillMapped | Removal::Kept => still.push(region),
            }
        }
        let names = still
            .iter()
            .map(|region| region.region.0.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let any = !still.is_empty();
        let kept: Vec<LeftOver> = current
            .into_iter()
            .chain(still)
            .chain(layers_kept)
            .chain(kept_now)
            .collect();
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
        let (layers_kept, regions): (Listed, Listed) = listed
            .into_iter()
            .partition(|(_, left)| left.kept.is_some());
        // Each entry that goes, and the one that takes its place, if any.
        let mut changed: Vec<(MachineId, LeftOver, Option<LeftOver>)> = Vec::new();
        for (id, region) in regions {
            if ours.contains(&region.region) || self.current(&id, &region) {
                continue;
            }
            match self.remove_one(&id, &region) {
                Removal::Removed => changed.push((id, region, None)),
                Removal::KeptFor(kept) => changed.push((id, region, Some(kept))),
                Removal::StillMapped | Removal::Kept => {}
            }
        }
        // Layers kept for a machine that is no longer this worker's to run:
        // given up, all at once, each machine's said with why.
        let going: Vec<(MachineId, LeftOver)> = layers_kept
            .into_iter()
            .filter(|(id, _)| self.kept_for(id).is_none())
            .collect();
        if !going.is_empty() {
            for (id, kept) in &going {
                tracing::info!(%id, layers = ?kept.under, reason = self.given_up_because(id), "the layers of memory kept for the machine are given up");
            }
            self.give_up_layers_with(
                &going.iter().map(|(_, kept)| kept.region.clone()).collect(),
                &going
                    .iter()
                    .flat_map(|(_, kept)| kept.under.iter().cloned())
                    .collect(),
            );
            changed.extend(going.into_iter().map(|(id, kept)| (id, kept, None)));
        }
        if changed.is_empty() {
            return;
        }
        let mut left = lock(&self.left_over);
        for (id, gone, instead) in changed {
            let entries = left.entry(id).or_default();
            if let Some(at) = entries.iter().position(|entry| *entry == gone) {
                let known = |kept: &LeftOver| {
                    entries.iter().any(|entry| {
                        entry.kept.is_some()
                            && entry.region == kept.region
                            && entry.under == kept.under
                    })
                };
                match instead {
                    Some(kept) if !known(&kept) => entries[at] = kept,
                    _ => {
                        entries.remove(at);
                    }
                }
            }
        }
        left.retain(|_, regions| !regions.is_empty());
        self.keep_left_over(&left);
    }
}

fn left_over_path<C: Cluster, P: Processes>(shared: &Shared<C, P>) -> PathBuf {
    path(&shared.parts.paths.held)
}
