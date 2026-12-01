use std::sync::atomic::Ordering;

use anyhow::anyhow;
use virtax_init_proto::init;
use virtax_machine::proto as machine;
use virtax_vmm as vmm;

use super::{Worker, phase, refused};
use crate::cluster::Cluster;
use crate::names::*;
use crate::state::{Disk, Machine, Net, Phase};
use crate::vmm::Processes;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Has {
    pub blocks: Vec<Disk>,
    pub nets: Vec<Net>,
}

impl From<&machine::Machine> for Has {
    fn from(held: &machine::Machine) -> Self {
        Self {
            blocks: held
                .blocks
                .iter()
                .map(|block| Disk {
                    name: block.name.as_str().into(),
                    volume: block.volume.as_str().into(),
                })
                .collect(),
            nets: held
                .nets
                .iter()
                .map(|net| Net {
                    name: net.name.as_str().into(),
                    address: net.address.clone(),
                })
                .collect(),
        }
    }
}

enum Device<'a> {
    Block(&'a Disk),
    Net(&'a Net),
}

enum Told {
    Nothing,
    Answered(Box<init::BeginRequest>),
    Pending,
}

impl Told {
    fn without(&self, device: &Device<'_>) -> bool {
        match (self, device) {
            (Self::Nothing, _) => true,
            (Self::Pending, _) => false,
            (Self::Answered(told), Device::Block(disk)) => !told
                .mounts
                .iter()
                .any(|mount| BlockName::from(mount.block.as_str()) == disk.name),
            (Self::Answered(told), Device::Net(net)) => !told
                .nets
                .iter()
                .any(|set| NetName::from(set.net.as_str()) == net.name),
        }
    }
}

impl<C: Cluster, P: Processes> Worker<C, P> {
    pub(super) async fn alter(&mut self, id: &MachineId, wanted: &Machine) {
        if let Err(error) = self.change(id, wanted).await {
            tracing::warn!(%id, "the machine is not changed yet: {error:#}");
        }
    }

    async fn change(&mut self, id: &MachineId, wanted: &Machine) -> anyhow::Result<()> {
        let Some(running) = self.running.get(id) else {
            return Ok(());
        };
        if running.phase != Phase::Running {
            return Ok(());
        }
        let had = running.has.clone();
        for net in had
            .nets
            .iter()
            .filter(|net| !wanted.shape.nets.contains(net))
        {
            tracing::info!(%id, net = %net.name, "the net leaves the machine");
            self.unplug(id, &Device::Net(net)).await?;
        }
        let told = self.answered(id, wanted);
        for disk in had
            .blocks
            .iter()
            .filter(|disk| disk.name != wanted.shape.boot && !wanted.disks.contains(disk))
        {
            match told.without(&Device::Block(disk)) {
                true => {
                    tracing::info!(%id, block = %disk.name, "the block leaves the machine");
                    self.unplug(id, &Device::Block(disk)).await?;
                }
                false => {
                    tracing::info!(%id, block = %disk.name, "the block leaves once init has let go of it");
                }
            }
        }
        let has = self.has(id);
        for net in wanted
            .shape
            .nets
            .iter()
            .filter(|net| !has.nets.iter().any(|held| held.name == net.name))
        {
            tracing::info!(%id, net = %net.name, "the net comes to the machine");
            let tap = self.tap(id, net)?;
            self.keep_held();
            self.plug(id, Plug::Net { net, tap }).await?;
        }
        let coming: Vec<Disk> = wanted
            .disks
            .iter()
            .filter(|disk| {
                disk.name != wanted.shape.boot
                    && !has.blocks.iter().any(|held| held.name == disk.name)
            })
            .cloned()
            .collect();
        if !coming.is_empty() {
            self.remember_volumes(id, wanted);
            self.warm(&coming).await?;
            for disk in &coming {
                tracing::info!(%id, block = %disk.name, "the block comes to the machine");
                self.plug(id, Plug::Block(disk)).await?;
            }
        }
        self.untap_left(id, wanted, &told);
        self.remember_volumes(id, wanted);
        Ok(())
    }

    pub(super) fn told(
        &self,
        id: &MachineId,
        wanted: &Machine,
    ) -> Option<anyhow::Result<init::BeginRequest>> {
        let begin = wanted.begin.as_ref()?;
        let has = &self.running.get(id)?.has;
        let nets: Vec<Net> = wanted
            .shape
            .nets
            .iter()
            .filter(|net| has.nets.contains(net))
            .cloned()
            .collect();
        Some(
            crate::inside::told(begin, self.parts.nets.settings(&nets)).map(|mut told| {
                told.mounts.retain(|mount| {
                    let block = BlockName::from(mount.block.as_str());
                    has.blocks.iter().any(|disk| disk.name == block)
                });
                told
            }),
        )
    }

    pub(super) fn tap(&mut self, id: &MachineId, net: &Net) -> anyhow::Result<String> {
        let tap = crate::vmm::tap_name(&self.parts.paths.taps, &id.0, &net.name.0);
        let entry = self.held.0.entry(id.clone()).or_default();
        if entry.taps.contains(&tap) {
            return Ok(tap);
        }
        entry.taps.push(tap.clone());
        match &self.parts.network {
            Some(network) => {
                let address = net
                    .address
                    .parse()
                    .map_err(|_| anyhow!("{} is not an address of a net", net.address))?;
                network
                    .lock()
                    .expect("the network is not poisoned")
                    .tap(&tap.parse()?, address)?;
            }
            None => self.parts.processes.make_tap(&tap)?,
        }
        Ok(tap)
    }

    pub(super) fn untap(&self, tap: &str) {
        match &self.parts.network {
            Some(network) => {
                let untapped = tap.parse().and_then(|tap| {
                    network
                        .lock()
                        .expect("the network is not poisoned")
                        .untap(&tap)
                });
                if let Err(error) = untapped {
                    tracing::warn!(%tap, "the tap stays: {error:#}");
                }
            }
            None => self.parts.processes.remove_tap(tap),
        }
    }

    fn answered(&self, id: &MachineId, wanted: &Machine) -> Told {
        if wanted.begin.is_none() {
            return Told::Nothing;
        }
        match self
            .running
            .get(id)
            .and_then(|running| running.telling.as_ref())
        {
            Some(telling) if telling.answered.load(Ordering::Acquire) => {
                Told::Answered(Box::new(telling.told.clone()))
            }
            Some(_) | None => Told::Pending,
        }
    }

    fn has(&self, id: &MachineId) -> Has {
        self.running
            .get(id)
            .map(|running| running.has.clone())
            .unwrap_or_default()
    }

    fn untap_left(&mut self, id: &MachineId, wanted: &Machine, told: &Told) {
        let has = self.has(id);
        let prefix = self.parts.paths.taps.clone();
        let staying: Vec<String> = wanted
            .shape
            .nets
            .iter()
            .chain(&has.nets)
            .map(|net| crate::vmm::tap_name(&prefix, &id.0, &net.name.0))
            .collect();
        let Some(entry) = self.held.0.get(id) else {
            return;
        };
        let left: Vec<String> = entry
            .taps
            .iter()
            .filter(|tap| !staying.contains(tap) && !self.routed_to(tap))
            .cloned()
            .collect();
        if left.is_empty() {
            return;
        }
        let settled = match told {
            Told::Nothing => true,
            Told::Pending => false,
            Told::Answered(told) => told
                .nets
                .iter()
                .all(|set| staying.contains(&crate::vmm::tap_name(&prefix, &id.0, &set.net))),
        };
        if !settled {
            return;
        }
        for tap in &left {
            tracing::info!(%id, %tap, "the tap of a net that left is taken away");
            self.untap(tap);
        }
        if let Some(entry) = self.held.0.get_mut(id) {
            entry.taps.retain(|tap| !left.contains(tap));
        }
        self.keep_held();
    }

    fn routed_to(&self, tap: &str) -> bool {
        let Ok(tap) = tap.parse::<virtax_network::TapName>() else {
            return false;
        };
        self.routed.as_ref().is_some_and(|routes| {
            routes
                .nets
                .iter()
                .any(|route| route.place == virtax_network::Place::Here { tap: tap.clone() })
        })
    }

    fn remember_volumes(&mut self, id: &MachineId, wanted: &Machine) {
        let has = self.has(id);
        let Some(entry) = self.held.0.get_mut(id) else {
            return;
        };
        let mut volumes: Vec<VolumeName> = Vec::new();
        for disk in wanted.disks.iter().chain(&has.blocks) {
            if !volumes.contains(&disk.volume) {
                volumes.push(disk.volume.clone());
            }
        }
        if entry.volumes != volumes {
            entry.volumes = volumes;
            self.keep_held();
        }
    }

    async fn plug(&mut self, id: &MachineId, plug: Plug<'_>) -> anyhow::Result<()> {
        let request = vmm::PlugRequest {
            plug: Some(match plug {
                Plug::Block(disk) => vmm::plug_request::Plug::Block(vmm::PlugBlock {
                    block: Some(machine::Block {
                        name: disk.name.0.clone(),
                        volume: disk.volume.0.clone(),
                    }),
                    file: None,
                }),
                Plug::Net { net, tap } => vmm::plug_request::Plug::Net(vmm::PlugNet {
                    net: Some(machine::Net {
                        name: net.name.0.clone(),
                        address: net.address.clone(),
                    }),
                    tap,
                }),
            }),
        };
        let running = self
            .running
            .get_mut(id)
            .ok_or_else(|| anyhow!("{id} has no vmm here"))?;
        let busy = running
            .orders
            .plug(request)
            .await
            .map_err(refused("plug a device in"))?
            .into_inner();
        running.phase = phase(busy.phase)?;
        running.has = busy.holding.as_ref().map(Has::from).unwrap_or_default();
        Ok(())
    }

    async fn unplug(&mut self, id: &MachineId, device: &Device<'_>) -> anyhow::Result<()> {
        let request = vmm::UnplugRequest {
            unplug: Some(match device {
                Device::Block(disk) => vmm::unplug_request::Unplug::Block(disk.name.0.clone()),
                Device::Net(net) => vmm::unplug_request::Unplug::Net(net.name.0.clone()),
            }),
        };
        let running = self
            .running
            .get_mut(id)
            .ok_or_else(|| anyhow!("{id} has no vmm here"))?;
        let busy = running
            .orders
            .unplug(request)
            .await
            .map_err(refused("unplug a device"))?
            .into_inner();
        running.phase = phase(busy.phase)?;
        running.has = busy.holding.as_ref().map(Has::from).unwrap_or_default();
        Ok(())
    }
}

enum Plug<'a> {
    Block(&'a Disk),
    Net { net: &'a Net, tap: String },
}
