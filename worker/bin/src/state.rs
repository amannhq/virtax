use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use virtax_storage as wire;

use crate::names::*;

/// The least of a worker's pool kept for what is new.
const RESERVE: u64 = 64 << 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stretch {
    pub on: PoolVolumeName,
    pub from: u64,
    pub to: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    pub on: PoolVolumeName,
    pub at: u64,
    pub by: NodeName,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerIs {
    Live { pushed: u64 },
    Frozen { whole: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layer {
    pub is: LayerIs,
    pub segments: Vec<Placed>,
}

impl Layer {
    pub fn is_whole(&self) -> bool {
        matches!(self.is, LayerIs::Frozen { whole: true })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    pub size: u64,
    pub frozen: Vec<LayerName>,
    pub live: Option<LayerName>,
    pub open: Option<NodeName>,
}

impl Volume {
    pub fn chain(&self) -> impl Iterator<Item = &LayerName> {
        self.frozen.iter().chain(&self.live)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryLayer {
    pub size: u64,
    pub segments: Vec<Placed>,
    pub whole: bool,
    pub here: BTreeSet<NodeName>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    pub name: BlockName,
    pub volume: VolumeName,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Net {
    pub name: NetName,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shape {
    pub cpus: u32,
    pub memory: u64,
    pub boot: BlockName,
    pub nets: Vec<Net>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Boot {
    Kernel {
        kernel: PathBuf,
        command_line: String,
        #[serde(default)]
        assets: Option<PathBuf>,
    },
    Firmware {
        firmware: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved(#[serde(with = "hex")] pub Vec<u8>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Stopped,
    Running,
    Paused,
    Hibernated,
}

impl std::fmt::Display for Phase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Stopped => "stopped",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Hibernated => "hibernated",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kept {
    ForCallers,
    ForTheMachineAlone,
    /// A point a move took of a running machine, which carries it on
    /// elsewhere; never one to hibernate into or to capture.
    WhileMoving,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Region {
    pub at: u64,
    pub size: u64,
    pub layers: Vec<MemoryLayerName>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taken {
    pub on: NodeName,
    pub state: Saved,
    pub memory: Vec<Region>,
    pub disks: Vec<Disk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub of: MachineId,
    pub kept: Kept,
    pub shape: Shape,
    pub boot: Boot,
    pub taken: Option<Taken>,
    #[serde(default)]
    pub kept_in_pool: bool,
    #[serde(default)]
    pub segments: Vec<Placed>,
    #[serde(default)]
    pub disks: Vec<Disk>,
    #[serde(default)]
    pub ready: bool,
}

impl Point {
    pub fn memory(&self) -> impl Iterator<Item = &MemoryLayerName> {
        self.taken
            .iter()
            .flat_map(|taken| &taken.memory)
            .flat_map(|region| &region.layers)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Most {
    pub cpus: u32,
    pub memory: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub shape: Shape,
    #[serde(default)]
    pub most: Option<Most>,
    pub boot: Boot,
    pub disks: Vec<Disk>,
    pub on: Option<NodeName>,
    pub phase: Phase,
    pub wanted: Phase,
    pub from: Option<PointId>,
    #[serde(default)]
    pub regions: Vec<Region>,
    #[serde(default)]
    pub begin: Option<Vec<u8>>,
    #[serde(default)]
    pub moving: Option<NodeName>,
    #[serde(default)]
    pub gently: Option<std::time::Duration>,
}

impl Machine {
    pub fn most(&self) -> Most {
        self.most.unwrap_or(Most {
            cpus: self.shape.cpus,
            memory: self.shape.memory,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub segment: u64,
    pub pools: Vec<Stretch>,
    pub counter: u64,
    pub volumes: BTreeMap<VolumeName, Volume>,
    pub layers: BTreeMap<LayerName, Layer>,
    pub memory: BTreeMap<MemoryLayerName, MemoryLayer>,
    #[serde(default)]
    pub points: BTreeMap<PointId, Point>,
    #[serde(default)]
    pub machines: BTreeMap<MachineId, Machine>,
    #[serde(default)]
    pub making: BTreeMap<VolumeName, Making>,
    #[serde(default)]
    pub failed: BTreeMap<VolumeName, String>,
    #[serde(default)]
    pub disks_waiting: BTreeMap<VolumeName, String>,
    #[serde(default)]
    pub images: BTreeSet<LayerName>,
    #[serde(default)]
    pub occupied: BTreeSet<(PoolVolumeName, u64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    pub image: String,
    pub size: u64,
    #[serde(default)]
    pub credentials: Option<Credentials>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wanted {
    Empty { size: u64 },
    Image(Image),
    Url { url: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Empty { size: u64 },
    Image { image: Image, digest: ImageDigest },
    Url { url: String },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Making {
    pub on: NodeName,
    pub step: Step,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Resolve(Image),
    Wait,
    Fail(String),
    Make {
        source: Source,
        layer: LayerName,
        before: Before,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Before {
    Nothing,
    Whole { size: u64, says: Option<Vec<u8>> },
    Half,
    Unsized,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum AnyLayer {
    Disk(LayerName),
    Memory(MemoryLayerName),
    State(PointId),
}

impl std::fmt::Display for AnyLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disk(layer) => write!(f, "disk layer {layer}"),
            Self::Memory(layer) => write!(f, "memory layer {layer}"),
            Self::State(point) => write!(f, "the state of point {point}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("no such volume {0}")]
    NoSuchVolume(VolumeName),
    #[error("no such layer {0}")]
    NoSuchLayer(LayerName),
    #[error("no such layer of memory {0}")]
    NoSuchMemoryLayer(MemoryLayerName),
    #[error("no such machine {0}")]
    NoSuchMachine(MachineId),
    #[error("no such point {0}")]
    NoSuchPoint(PointId),
    #[error("{0} exists already")]
    Exists(String),
    #[error("the pool has no free segment")]
    PoolFull,
    #[error(
        "the pool has {free} segments free and keeps {kept} for what is new: a disk that exists already waits for room"
    )]
    Reserved { free: u64, kept: u64 },
    #[error("{0}")]
    Wrong(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Transition {
        machine: MachineId,
        to: Phase,
        on: NodeName,
    },
    Taken {
        point: PointId,
        machine: MachineId,
        taken: Taken,
    },
    Kept(PointId),
    Regions {
        machine: MachineId,
        regions: Vec<Region>,
    },
    Frozen {
        volume: VolumeName,
        live: LayerName,
    },
    Pushed {
        layer: LayerName,
        through: u64,
    },
    GivenBack {
        layer: LayerName,
        segments: Vec<(PoolVolumeName, u64)>,
        by: NodeName,
    },
    Whole(AnyLayer),
    Here {
        layer: MemoryLayerName,
        on: NodeName,
    },
    Gone {
        layer: MemoryLayerName,
        on: NodeName,
    },
    DiskReady {
        disk: VolumeName,
        size: u64,
        says: Option<virtax_machine::proto::ImageSays>,
    },
    DiskFailed {
        disk: VolumeName,
        why: String,
    },
    /// Why a disk being made waits, in words; none once it no longer does.
    DiskWaiting {
        disk: VolumeName,
        why: Option<String>,
    },
    Resolved {
        disk: VolumeName,
        digest: ImageDigest,
    },
    Unreadable {
        layer: LayerName,
        why: String,
    },
    Moved {
        machine: MachineId,
        to: NodeName,
        from: PointId,
    },
    Stayed {
        machine: MachineId,
        why: String,
    },
    Waiting {
        machine: MachineId,
        why: Option<String>,
    },
}

impl State {
    pub fn new(segment: u64, pools: Vec<Stretch>) -> Self {
        Self {
            segment,
            pools,
            counter: 0,
            volumes: BTreeMap::new(),
            layers: BTreeMap::new(),
            memory: BTreeMap::new(),
            points: BTreeMap::new(),
            machines: BTreeMap::new(),
            making: BTreeMap::new(),
            failed: BTreeMap::new(),
            disks_waiting: BTreeMap::new(),
            images: BTreeSet::new(),
            occupied: BTreeSet::new(),
        }
    }

    pub fn fresh_layer(&mut self, of: &str) -> LayerName {
        self.counter += 1;
        LayerName(format!("{of}.{}", self.counter))
    }

    pub fn make(&mut self, disk: VolumeName, wanted: Wanted, on: NodeName) -> Result<(), Refused> {
        if self.volumes.contains_key(&disk) || self.making.contains_key(&disk) {
            return Err(Refused::Exists(format!("volume {disk}")));
        }
        let step = match wanted {
            Wanted::Image(image) => Step::Resolve(image),
            Wanted::Empty { size } => self.made_from(&disk, Source::Empty { size }),
            Wanted::Url { url } => self.made_from(&disk, Source::Url { url }),
        };
        self.failed.remove(&disk);
        self.making.insert(disk, Making { on, step });
        Ok(())
    }

    fn made_from(&mut self, disk: &VolumeName, source: Source) -> Step {
        let layer = self.fresh_layer(&disk.0);
        self.layers.insert(
            layer.clone(),
            Layer {
                is: LayerIs::Frozen { whole: false },
                segments: Vec::new(),
            },
        );
        Step::Make {
            source,
            layer,
            before: Before::Nothing,
        }
    }

    pub fn add_volume(
        &mut self,
        name: VolumeName,
        size: u64,
        over: &[LayerName],
    ) -> Result<LayerName, Refused> {
        if self.volumes.contains_key(&name) {
            return Err(Refused::Exists(format!("volume {name}")));
        }
        if let Some(missing) = over.iter().find(|layer| !self.layers.contains_key(*layer)) {
            return Err(Refused::NoSuchLayer(missing.clone()));
        }
        let live = self.fresh_layer(&name.0);
        self.layers.insert(
            live.clone(),
            Layer {
                is: LayerIs::Live { pushed: 0 },
                segments: Vec::new(),
            },
        );
        self.volumes.insert(
            name,
            Volume {
                size,
                frozen: over.to_vec(),
                live: Some(live.clone()),
                open: None,
            },
        );
        Ok(live)
    }

    pub fn copied(&mut self, from: &VolumeName, as_: VolumeName) -> Result<LayerName, Refused> {
        let source = self
            .volumes
            .get(from)
            .ok_or_else(|| Refused::NoSuchVolume(from.clone()))?;
        if source.live.is_some() {
            return Err(Refused::Wrong(format!(
                "{from} has a live layer: only a frozen disk is copied"
            )));
        }
        let (size, over) = (source.size, source.frozen.clone());
        self.add_volume(as_, size, &over)
    }

    fn frozen_disk(&mut self, of: &VolumeName, as_: VolumeName) -> Result<(), Refused> {
        let source = self
            .volumes
            .get(of)
            .ok_or_else(|| Refused::NoSuchVolume(of.clone()))?;
        let disk = Volume {
            size: source.size,
            frozen: source.frozen.clone(),
            live: None,
            open: None,
        };
        match self.volumes.contains_key(&as_) {
            true => Err(Refused::Exists(format!("volume {as_}"))),
            false => {
                self.volumes.insert(as_, disk);
                Ok(())
            }
        }
    }

    fn used(&self) -> BTreeSet<(&PoolVolumeName, u64)> {
        self.layers
            .values()
            .flat_map(|layer| &layer.segments)
            .chain(self.memory.values().flat_map(|layer| &layer.segments))
            .chain(self.points.values().flat_map(|point| &point.segments))
            .map(|placed| (&placed.on, placed.at))
            .chain(self.occupied.iter().map(|(on, at)| (on, *at)))
            .collect()
    }

    fn free(&self, also: &BTreeSet<(PoolVolumeName, u64)>) -> Option<(PoolVolumeName, u64)> {
        let mut used = self.used();
        used.extend(also.iter().map(|(on, at)| (on, *at)));
        self.pools.iter().find_map(|stretch| {
            let first = stretch.from.next_multiple_of(self.segment);
            (0..)
                .map(|index| first + index * self.segment)
                .take_while(|at| at + self.segment <= stretch.to)
                .find(|at| !used.contains(&(&stretch.on, *at)))
                .map(|at| (stretch.on.clone(), at))
        })
    }

    /// How many of this worker's segments are kept for what is new: 5% of its
    /// stretches of the pool, and at least 64 GiB of them, but never more than
    /// half of them.
    pub fn kept(&self) -> u64 {
        let segments: u64 = self
            .pools
            .iter()
            .map(|stretch| {
                let first = stretch.from.next_multiple_of(self.segment);
                stretch.to.saturating_sub(first) / self.segment
            })
            .sum();
        (segments / 20)
            .max(RESERVE.div_ceil(self.segment))
            .min(segments / 2)
    }

    fn free_count(&self, also: &BTreeSet<(PoolVolumeName, u64)>) -> u64 {
        let mut used = self.used();
        used.extend(also.iter().map(|(on, at)| (on, *at)));
        self.pools
            .iter()
            .map(|stretch| {
                let first = stretch.from.next_multiple_of(self.segment);
                (0..)
                    .map(|index| first + index * self.segment)
                    .take_while(|at| at + self.segment <= stretch.to)
                    .filter(|at| !used.contains(&(&stretch.on, *at)))
                    .count() as u64
            })
            .sum()
    }

    /// Whether a layer is what a disk that exists already writes to: its writes
    /// wait while the pool is down to what is kept for what is new.
    fn writes_of_an_existing_disk(&self, layer: &AnyLayer) -> bool {
        let AnyLayer::Disk(name) = layer else {
            return false;
        };
        let made = self
            .making
            .values()
            .any(|making| matches!(&making.step, Step::Make { layer: made, .. } if made == name));
        !made
            && !self.images.contains(name)
            && self
                .volumes
                .values()
                .any(|volume| volume.live.as_ref() == Some(name))
    }

    pub fn grant(&mut self, layer: &AnyLayer, by: &NodeName) -> Result<Placed, Refused> {
        self.grant_avoiding(layer, by, &BTreeSet::new())
    }

    pub fn grant_avoiding(
        &mut self,
        layer: &AnyLayer,
        by: &NodeName,
        also: &BTreeSet<(PoolVolumeName, u64)>,
    ) -> Result<Placed, Refused> {
        if self.writes_of_an_existing_disk(layer) {
            let (free, kept) = (self.free_count(also), self.kept());
            if free <= kept {
                return Err(Refused::Reserved { free, kept });
            }
        }
        let (on, at) = self.free(also).ok_or(Refused::PoolFull)?;
        let placed = Placed {
            on,
            at,
            by: by.clone(),
        };
        let segments = match layer {
            AnyLayer::Disk(name) => {
                &mut self
                    .layers
                    .get_mut(name)
                    .ok_or_else(|| Refused::NoSuchLayer(name.clone()))?
                    .segments
            }
            AnyLayer::Memory(name) => {
                &mut self
                    .memory
                    .get_mut(name)
                    .ok_or_else(|| Refused::NoSuchMemoryLayer(name.clone()))?
                    .segments
            }
            AnyLayer::State(point) => {
                &mut self
                    .points
                    .get_mut(point)
                    .ok_or_else(|| Refused::NoSuchPoint(point.clone()))?
                    .segments
            }
        };
        segments.push(placed.clone());
        Ok(placed)
    }

    pub fn volume(&self, name: &VolumeName) -> Result<(wire::Volume, Vec<wire::Segment>), Refused> {
        let volume = self
            .volumes
            .get(name)
            .ok_or_else(|| Refused::NoSuchVolume(name.clone()))?;
        let chain = volume
            .frozen
            .iter()
            .map(|layer| wire::Layer {
                layer: layer.0.clone(),
                is: wire::layer::Is::Frozen.into(),
            })
            .chain(volume.live.iter().map(|layer| wire::Layer {
                layer: layer.0.clone(),
                is: wire::layer::Is::Live.into(),
            }))
            .collect();
        let mut seen = BTreeSet::new();
        let segments = volume
            .chain()
            .filter_map(|name| self.layers.get(name).map(|layer| (name, layer)))
            .flat_map(|(name, layer)| {
                layer
                    .segments
                    .iter()
                    .map(move |placed| (placed, name, layer.is_whole()))
            })
            .filter(|(placed, _, _)| seen.insert((placed.on.clone(), placed.at)))
            .map(|(placed, name, whole)| segment(placed, wire_disk(name), whole))
            .collect();
        Ok((
            wire::Volume {
                name: name.0.clone(),
                size: volume.size,
                chain,
                open: volume.open.as_ref().map(|node| node.0.clone()),
            },
            segments,
        ))
    }

    pub fn memory_layer(&self, name: &MemoryLayerName) -> Result<Vec<wire::Segment>, Refused> {
        let layer = self
            .memory
            .get(name)
            .ok_or_else(|| Refused::NoSuchMemoryLayer(name.clone()))?;
        let mut seen = BTreeSet::new();
        Ok(layer
            .segments
            .iter()
            .filter(|placed| seen.insert((placed.on.clone(), placed.at)))
            .map(|placed| segment(placed, wire_memory(name), layer.whole))
            .collect())
    }

    pub fn state_segments(&self, point: &PointId) -> Result<Vec<wire::Segment>, Refused> {
        let found = self
            .points
            .get(point)
            .ok_or_else(|| Refused::NoSuchPoint(point.clone()))?;
        Ok(found
            .segments
            .iter()
            .map(|placed| segment(placed, wire_state(point), found.kept_in_pool))
            .collect())
    }

    pub fn apply(&mut self, change: &Change) -> Result<(), Refused> {
        self.applied(change)?;
        let ready: Vec<PointId> = self
            .points
            .iter()
            .filter(|(_, point)| !point.ready && point.kept_in_pool && self.is_whole(point))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ready {
            if let Some(point) = self.points.get_mut(&id) {
                point.ready = true;
            }
        }
        Ok(())
    }

    fn applied(&mut self, change: &Change) -> Result<(), Refused> {
        match change {
            Change::Transition { machine, to, on } => self.transition(machine, *to, on),
            Change::Taken { point, taken, .. } => self.taken(point, taken),
            Change::Kept(point) | Change::Whole(AnyLayer::State(point)) => {
                self.points
                    .get_mut(point)
                    .ok_or_else(|| Refused::NoSuchPoint(point.clone()))?
                    .kept_in_pool = true;
                Ok(())
            }
            Change::Regions { machine, regions } => {
                self.machines
                    .get_mut(machine)
                    .ok_or_else(|| Refused::NoSuchMachine(machine.clone()))?
                    .regions
                    .clone_from(regions);
                for region in regions {
                    for layer in &region.layers {
                        self.memory
                            .entry(layer.clone())
                            .or_insert_with(|| MemoryLayer {
                                size: region.size,
                                segments: Vec::new(),
                                whole: false,
                                here: BTreeSet::new(),
                            });
                    }
                }
                Ok(())
            }
            Change::Frozen { volume, live } => {
                let found = self
                    .volumes
                    .get_mut(volume)
                    .ok_or_else(|| Refused::NoSuchVolume(volume.clone()))?;
                if found.live.as_ref() == Some(live) {
                    return Ok(());
                }
                let old = found
                    .live
                    .replace(live.clone())
                    .ok_or_else(|| Refused::Wrong(format!("{volume} had no live layer")))?;
                found.frozen.push(old.clone());
                if let Some(layer) = self.layers.get_mut(&old) {
                    layer.is = LayerIs::Frozen { whole: false };
                }
                self.layers.entry(live.clone()).or_insert_with(|| Layer {
                    is: LayerIs::Live { pushed: 0 },
                    segments: Vec::new(),
                });
                Ok(())
            }
            Change::GivenBack {
                layer,
                segments,
                by,
            } => {
                if let Some(found) = self.layers.get_mut(layer) {
                    found.segments.retain(|placed| {
                        placed.by != *by
                            || !segments
                                .iter()
                                .any(|(on, at)| *on == placed.on && *at == placed.at)
                    });
                }
                Ok(())
            }
            Change::Pushed { layer, through } => {
                let found = self
                    .layers
                    .get_mut(layer)
                    .ok_or_else(|| Refused::NoSuchLayer(layer.clone()))?;
                if let LayerIs::Live { pushed } = &mut found.is {
                    *pushed = (*pushed).max(*through);
                }
                Ok(())
            }
            Change::Whole(AnyLayer::Disk(layer)) => {
                self.layers
                    .get_mut(layer)
                    .ok_or_else(|| Refused::NoSuchLayer(layer.clone()))?
                    .is = LayerIs::Frozen { whole: true };
                Ok(())
            }
            Change::Whole(AnyLayer::Memory(layer)) => {
                self.memory
                    .get_mut(layer)
                    .ok_or_else(|| Refused::NoSuchMemoryLayer(layer.clone()))?
                    .whole = true;
                Ok(())
            }
            Change::Here { layer, on } => {
                self.memory
                    .get_mut(layer)
                    .ok_or_else(|| Refused::NoSuchMemoryLayer(layer.clone()))?
                    .here
                    .insert(on.clone());
                Ok(())
            }
            Change::Gone { layer, on } => {
                if let Some(found) = self.memory.get_mut(layer) {
                    found.here.remove(on);
                }
                Ok(())
            }
            Change::DiskReady { disk, size, .. } => {
                let layer = self.made_into(disk)?;
                self.making.remove(disk);
                self.add_volume(disk.clone(), *size, &[layer])?;
                Ok(())
            }
            Change::DiskFailed { disk, why } => {
                let making = self
                    .making
                    .remove(disk)
                    .ok_or_else(|| Refused::NoSuchVolume(disk.clone()))?;
                if let Step::Make { layer, .. } = making.step {
                    self.layers.remove(&layer);
                }
                self.failed.insert(disk.clone(), why.clone());
                Ok(())
            }
            Change::Resolved { disk, digest } => {
                let making = self
                    .making
                    .get(disk)
                    .ok_or_else(|| Refused::NoSuchVolume(disk.clone()))?;
                let Step::Resolve(image) = &making.step else {
                    return Err(Refused::Wrong(format!(
                        "volume {disk} is not waiting for its image to be resolved"
                    )));
                };
                let source = Source::Image {
                    image: image.clone(),
                    digest: digest.clone(),
                };
                let step = self.made_from(disk, source);
                if let Some(making) = self.making.get_mut(disk) {
                    making.step = step;
                }
                Ok(())
            }
            Change::Unreadable { .. } => Ok(()),
            Change::DiskWaiting { disk, why } => {
                match why {
                    Some(why) => self.disks_waiting.insert(disk.clone(), why.clone()),
                    None => self.disks_waiting.remove(disk),
                };
                Ok(())
            }
            Change::Moved { machine, to, from } => {
                let found = self
                    .machines
                    .get_mut(machine)
                    .ok_or_else(|| Refused::NoSuchMachine(machine.clone()))?;
                found.on = Some(to.clone());
                found.from = Some(from.clone());
                found.moving = None;
                found.phase = Phase::Stopped;
                Ok(())
            }
            Change::Stayed { machine, .. } => {
                self.machines
                    .get_mut(machine)
                    .ok_or_else(|| Refused::NoSuchMachine(machine.clone()))?
                    .moving = None;
                Ok(())
            }
            Change::Waiting { machine, .. } => self
                .machines
                .get(machine)
                .map(|_| ())
                .ok_or_else(|| Refused::NoSuchMachine(machine.clone())),
        }
    }

    fn made_into(&self, disk: &VolumeName) -> Result<LayerName, Refused> {
        match self.making.get(disk).map(|making| &making.step) {
            Some(Step::Make { layer, .. }) => Ok(layer.clone()),
            Some(Step::Resolve(_) | Step::Wait | Step::Fail(_)) => Err(Refused::Wrong(format!(
                "volume {disk} has no layer being made yet"
            ))),
            None => Err(Refused::NoSuchVolume(disk.clone())),
        }
    }

    fn transition(&mut self, id: &MachineId, to: Phase, on: &NodeName) -> Result<(), Refused> {
        let machine = self
            .machines
            .get_mut(id)
            .ok_or_else(|| Refused::NoSuchMachine(id.clone()))?;
        let was = machine.phase;
        machine.phase = to;
        let disks = machine.disks.clone();
        let mut forgotten = None;
        let called_off = matches!(to, Phase::Running | Phase::Paused)
            && was != Phase::Hibernated
            && machine.wanted == Phase::Hibernated;
        if called_off {
            machine.wanted = to;
        }
        let open = match to {
            Phase::Running | Phase::Paused => {
                forgotten = machine.from.take().filter(|_| was == Phase::Hibernated);
                machine.on = Some(on.clone());
                Some(on.clone())
            }
            Phase::Stopped => {
                machine.regions.clear();
                machine.wanted = Phase::Stopped;
                None
            }
            Phase::Hibernated => {
                machine.regions.clear();
                machine.on = None;
                None
            }
        };
        for disk in &disks {
            if let Some(volume) = self.volumes.get_mut(&disk.volume) {
                volume.open = open.clone();
            }
        }
        let mut gone: Vec<PointId> = forgotten.into_iter().collect();
        if called_off {
            gone.extend(
                self.points
                    .iter()
                    .filter(|(_, point)| {
                        point.of == *id
                            && point.kept == Kept::ForTheMachineAlone
                            && point.taken.is_some()
                    })
                    .map(|(point, _)| point.clone()),
            );
        }
        for point in gone {
            if let Some(gone) = self.points.remove(&point) {
                for disk in gone.taken.into_iter().flat_map(|taken| taken.disks) {
                    self.volumes.remove(&disk.volume);
                }
            }
        }
        Ok(())
    }

    fn taken(&mut self, id: &PointId, taken: &Taken) -> Result<(), Refused> {
        if !self.points.contains_key(id)
            && let Some((of, moving)) = self
                .machines
                .iter()
                .find(|(_, machine)| machine.moving.is_some())
        {
            let point = Point {
                of: of.clone(),
                kept: Kept::ForTheMachineAlone,
                shape: moving.shape.clone(),
                boot: moving.boot.clone(),
                taken: None,
                kept_in_pool: false,
                segments: Vec::new(),
                disks: Vec::new(),
                ready: false,
            };
            self.points.insert(id.clone(), point);
        }
        let point = self
            .points
            .get(id)
            .ok_or_else(|| Refused::NoSuchPoint(id.clone()))?;
        if point.taken.is_some() {
            return Ok(());
        }
        let (kept, of) = (point.kept.clone(), point.of.clone());
        let source = self
            .machines
            .get(&of)
            .ok_or_else(|| Refused::NoSuchMachine(of.clone()))?
            .disks
            .clone();
        for (disk, frozen) in source.iter().zip(&taken.disks) {
            self.frozen_disk(&disk.volume, frozen.volume.clone())?;
        }
        for region in &taken.memory {
            for layer in &region.layers {
                self.memory
                    .entry(layer.clone())
                    .or_insert_with(|| MemoryLayer {
                        size: region.size,
                        segments: Vec::new(),
                        whole: false,
                        here: BTreeSet::new(),
                    });
            }
        }
        if let Some(point) = self.points.get_mut(id) {
            point.taken = Some(taken.clone());
        }
        if kept == Kept::ForTheMachineAlone
            && let Some(machine) = self.machines.get_mut(&of)
        {
            machine.from = Some(id.clone());
        }
        Ok(())
    }

    pub fn is_whole(&self, point: &Point) -> bool {
        let Some(taken) = &point.taken else {
            return false;
        };
        let memory = point
            .memory()
            .all(|layer| self.memory.get(layer).is_some_and(|layer| layer.whole));
        let disks = taken.disks.iter().all(|disk| {
            self.volumes.get(&disk.volume).is_some_and(|volume| {
                volume
                    .chain()
                    .all(|layer| self.layers.get(layer).is_some_and(Layer::is_whole))
            })
        });
        memory && disks
    }

    pub fn has_disk_layer(&self, layer: &LayerName) -> bool {
        self.layers.contains_key(layer)
            || self.images.contains(layer)
            || self
                .volumes
                .values()
                .any(|volume| volume.chain().any(|held| held == layer))
            || self.making.values().any(
                |making| matches!(&making.step, Step::Make { layer: made, .. } if made == layer),
            )
    }

    pub fn in_points(&self, layer: &MemoryLayerName) -> bool {
        self.points
            .values()
            .any(|point| point.memory().any(|held| held == layer))
    }

    pub fn here<'a>(
        &'a self,
        node: &'a NodeName,
    ) -> impl Iterator<Item = (&'a MachineId, &'a Machine)> {
        self.machines
            .iter()
            .filter(move |(_, machine)| machine.on.as_ref() == Some(node))
    }
}

fn wire_disk(name: &LayerName) -> wire::AnyLayer {
    wire::AnyLayer {
        kind: Some(wire::any_layer::Kind::Disk(name.0.clone())),
    }
}

fn wire_memory(name: &MemoryLayerName) -> wire::AnyLayer {
    wire::AnyLayer {
        kind: Some(wire::any_layer::Kind::Memory(name.0.clone())),
    }
}

fn wire_state(point: &PointId) -> wire::AnyLayer {
    wire::AnyLayer {
        kind: Some(wire::any_layer::Kind::State(point.0.clone())),
    }
}

pub fn wire_layer(layer: &AnyLayer) -> wire::AnyLayer {
    match layer {
        AnyLayer::Disk(name) => wire_disk(name),
        AnyLayer::Memory(name) => wire_memory(name),
        AnyLayer::State(point) => wire_state(point),
    }
}

pub fn segment(placed: &Placed, layer: wire::AnyLayer, sealed: bool) -> wire::Segment {
    wire::Segment {
        on: placed.on.0.clone(),
        at: placed.at,
        r#use: Some(match sealed {
            true => wire::segment::Use::Sealed(wire::Sealed { layer: Some(layer) }),
            false => wire::segment::Use::Held(wire::Held {
                by: placed.by.0.clone(),
                layer: Some(layer),
            }),
        }),
    }
}

mod hex {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        let text: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        serializer.serialize_str(&text)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        (0..text.len())
            .step_by(2)
            .map(|at| {
                text.get(at..at + 2)
                    .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                    .ok_or_else(|| serde::de::Error::custom("not hexadecimal"))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;

    #[test]
    fn an_existing_disk_s_writes_stop_taking_the_pool_at_what_is_kept_for_what_is_new() {
        let mut state = State::new(
            GIB,
            vec![Stretch {
                on: "pool".into(),
                from: 0,
                to: 200 * GIB,
            }],
        );
        assert_eq!(state.kept(), 64, "64 GiB, more than 5% of 200 GiB");
        let live = LayerName::from("lyr_live");
        state.volumes.insert(
            VolumeName::from("dsk_old"),
            Volume {
                size: 10 * GIB,
                frozen: Vec::new(),
                live: Some(live.clone()),
                open: None,
            },
        );
        state.layers.insert(
            live.clone(),
            Layer {
                is: LayerIs::Live { pushed: 0 },
                segments: Vec::new(),
            },
        );
        let existing = AnyLayer::Disk(live.clone());
        let mut granted = 0;
        let refused = loop {
            match state.grant(&existing, &node()) {
                Ok(_) => granted += 1,
                Err(refused) => break refused,
            }
        };
        assert_eq!(granted, 136);
        assert_eq!(refused, Refused::Reserved { free: 64, kept: 64 });

        let made = LayerName::from("lyr_made");
        state.making.insert(
            VolumeName::from("dsk_new"),
            Making {
                on: node(),
                step: Step::Make {
                    source: Source::Empty { size: GIB },
                    layer: made.clone(),
                    before: Before::Nothing,
                },
            },
        );
        state.layers.insert(
            made.clone(),
            Layer {
                is: LayerIs::Live { pushed: 0 },
                segments: Vec::new(),
            },
        );
        assert!(state.grant(&AnyLayer::Disk(made), &node()).is_ok());
        let memory = MemoryLayerName::from("mem_put_away");
        state.memory.insert(
            memory.clone(),
            MemoryLayer {
                size: GIB,
                segments: Vec::new(),
                whole: false,
                here: BTreeSet::new(),
            },
        );
        assert!(state.grant(&AnyLayer::Memory(memory), &node()).is_ok());
        assert!(matches!(
            state.grant(&existing, &node()),
            Err(Refused::Reserved { free: 62, kept: 64 })
        ));

        state.layers.get_mut(&live).unwrap().segments.truncate(100);
        assert!(state.grant(&existing, &node()).is_ok(), "room is back");
    }

    #[test]
    fn a_small_pool_keeps_no_more_than_half_of_itself() {
        let state = State::new(
            GIB,
            vec![Stretch {
                on: "pool".into(),
                from: 0,
                to: 20 * GIB,
            }],
        );
        assert_eq!(state.kept(), 10);
    }

    fn state() -> State {
        State::new(
            64 * MIB,
            vec![
                Stretch {
                    on: "one".into(),
                    from: 0,
                    to: 128 * MIB,
                },
                Stretch {
                    on: "two".into(),
                    from: 10,
                    to: 200 * MIB,
                },
            ],
        )
    }

    fn node() -> NodeName {
        "worker".into()
    }

    fn machine(disks: Vec<Disk>) -> Machine {
        Machine {
            most: None,
            shape: Shape {
                cpus: 1,
                memory: MIB,
                boot: "root".into(),
                nets: Vec::new(),
            },
            boot: Boot::Kernel {
                kernel: "/kernel".into(),
                command_line: String::new(),
                assets: None,
            },
            disks,
            on: Some(node()),
            phase: Phase::Running,
            wanted: Phase::Running,
            from: None,
            regions: Vec::new(),
            moving: None,
            gently: None,
            begin: None,
        }
    }

    fn frozen_base(state: &mut State) {
        state.layers.insert(
            "base".into(),
            Layer {
                is: LayerIs::Frozen { whole: false },
                segments: Vec::new(),
            },
        );
    }

    #[test]
    fn segments_are_granted_in_order_until_the_pool_is_full() {
        let mut state = state();
        frozen_base(&mut state);
        let layer = AnyLayer::Disk("base".into());
        let granted: Vec<_> = (0..5)
            .map(|_| {
                state
                    .grant(&layer, &node())
                    .map(|placed| (placed.on.0, placed.at))
            })
            .collect();
        assert_eq!(
            granted,
            vec![
                Ok(("one".into(), 0)),
                Ok(("one".into(), 64 * MIB)),
                Ok(("two".into(), 64 * MIB)),
                Ok(("two".into(), 128 * MIB)),
                Err(Refused::PoolFull),
            ]
        );
    }

    #[test]
    fn segments_given_back_are_no_longer_the_layers_and_are_granted_again() {
        let mut state = state();
        frozen_base(&mut state);
        let layer = AnyLayer::Disk("base".into());
        let first = state.grant(&layer, &node()).unwrap();
        let second = state.grant(&layer, &node()).unwrap();
        let given = Change::GivenBack {
            layer: "base".into(),
            segments: vec![(first.on.clone(), first.at)],
            by: node(),
        };
        state.apply(&given).unwrap();
        state.apply(&given).unwrap();
        state
            .apply(&Change::GivenBack {
                layer: "base".into(),
                segments: vec![(second.on.clone(), second.at)],
                by: "another-worker".into(),
            })
            .unwrap();
        let held: Vec<_> = state.layers[&LayerName::from("base")]
            .segments
            .iter()
            .map(|placed| (placed.on.clone(), placed.at))
            .collect();
        assert_eq!(held, vec![(second.on.clone(), second.at)]);
        let again = state.grant(&layer, &node()).unwrap();
        assert_eq!((again.on, again.at), (first.on, first.at));
    }

    #[test]
    fn a_capture_makes_frozen_disks_and_memory_and_a_point_is_whole_once_the_pool_has_them() {
        let mut state = state();
        frozen_base(&mut state);
        let first = state
            .add_volume("m.root".into(), MIB, &["base".into()])
            .unwrap();
        state.machines.insert(
            "m".into(),
            machine(vec![Disk {
                name: "root".into(),
                volume: "m.root".into(),
            }]),
        );
        state.points.insert(
            "p".into(),
            Point {
                of: "m".into(),
                kept: Kept::ForCallers,
                shape: state.machines[&MachineId::from("m")].shape.clone(),
                boot: state.machines[&MachineId::from("m")].boot.clone(),
                taken: None,
                kept_in_pool: false,
                segments: Vec::new(),
                disks: Vec::new(),
                ready: false,
            },
        );
        state
            .apply(&Change::Frozen {
                volume: "m.root".into(),
                live: "m.root.next".into(),
            })
            .unwrap();
        let taken = Taken {
            on: node(),
            state: Saved(vec![1, 2, 255]),
            memory: vec![Region {
                at: 0,
                size: MIB,
                layers: vec!["m.1".into()],
            }],
            disks: vec![Disk {
                name: "root".into(),
                volume: "p.root".into(),
            }],
        };
        state
            .apply(&Change::Taken {
                point: "p".into(),
                machine: "m".into(),
                taken: taken.clone(),
            })
            .unwrap();
        let disk = &state.volumes[&VolumeName::from("p.root")];
        assert_eq!(disk.frozen, vec![LayerName::from("base"), first.clone()]);
        assert_eq!(disk.live, None);
        let point = state.points[&PointId::from("p")].clone();
        assert!(!state.is_whole(&point));
        for change in [
            Change::Whole(AnyLayer::Memory("m.1".into())),
            Change::Whole(AnyLayer::Disk("base".into())),
            Change::Whole(AnyLayer::Disk(first)),
        ] {
            state.apply(&change).unwrap();
        }
        assert!(state.is_whole(&point));
        let copy = state.copied(&"p.root".into(), "n.root".into()).unwrap();
        assert_eq!(state.volumes[&VolumeName::from("n.root")].live, Some(copy));
        assert!(state.copied(&"m.root".into(), "again".into()).is_err());
        let text = serde_json::to_string(&taken).unwrap();
        assert!(text.contains("\"0102ff\""));
        assert_eq!(serde_json::from_str::<Taken>(&text).unwrap(), taken);
    }

    #[test]
    fn a_hibernated_machine_keeps_its_point_until_it_runs_again() {
        let mut state = state();
        state.add_volume("m.root".into(), MIB, &[]).unwrap();
        state.machines.insert(
            "m".into(),
            machine(vec![Disk {
                name: "root".into(),
                volume: "m.root".into(),
            }]),
        );
        state.points.insert(
            "m.sleep".into(),
            Point {
                of: "m".into(),
                kept: Kept::ForTheMachineAlone,
                shape: state.machines[&MachineId::from("m")].shape.clone(),
                boot: state.machines[&MachineId::from("m")].boot.clone(),
                taken: None,
                kept_in_pool: false,
                segments: Vec::new(),
                disks: Vec::new(),
                ready: false,
            },
        );
        state
            .apply(&Change::Frozen {
                volume: "m.root".into(),
                live: "m.root.2".into(),
            })
            .unwrap();
        state
            .apply(&Change::Taken {
                point: "m.sleep".into(),
                machine: "m".into(),
                taken: Taken {
                    on: node(),
                    state: Saved(Vec::new()),
                    memory: Vec::new(),
                    disks: vec![Disk {
                        name: "root".into(),
                        volume: "m.sleep.root".into(),
                    }],
                },
            })
            .unwrap();
        let to = |phase| Change::Transition {
            machine: "m".into(),
            to: phase,
            on: node(),
        };
        state.apply(&to(Phase::Hibernated)).unwrap();
        let slept = &state.machines[&MachineId::from("m")];
        assert_eq!(slept.on, None);
        assert_eq!(slept.from, Some("m.sleep".into()));
        assert_eq!(state.volumes[&VolumeName::from("m.root")].open, None);
        state.apply(&to(Phase::Running)).unwrap();
        assert!(state.points.is_empty());
        assert!(
            !state
                .volumes
                .contains_key(&VolumeName::from("m.sleep.root"))
        );
        assert_eq!(
            state.volumes[&VolumeName::from("m.root")].open,
            Some(node())
        );
    }
}
