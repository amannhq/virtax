//! A switch cut short: a machine this worker holds paused, which the cluster
//! still has here and moving to another worker, as a worker whose program
//! stopped between the switch's pause and its agreement leaves it. Its disks
//! may have been let go as they are and its packets sent to the other worker;
//! both are taken back before the machine runs on here.

use super::redirect::Toward;
use super::{Cluster, Hand, Processes};
use crate::names::*;
use crate::state::{Change, Machine};

impl<C: Cluster, P: Processes> Hand<C, P> {
    /// Whether `id`, paused here, may be the machine of a switch cut short:
    /// the cluster has it moving elsewhere, or the storage server says one of
    /// its disks is let go as it is.
    pub(super) fn half_switched(&self, id: &MachineId, wanted: &Machine) -> bool {
        let _ = id;
        let node = self.node();
        let moving_away = wanted.moving.as_ref().is_some_and(|to| *to != node);
        let released = self.parts.link.heard.read(|heard| {
            wanted
                .disks
                .iter()
                .any(|disk| heard.released.contains_key(&disk.volume))
        });
        moving_away || released
    }

    /// Undoes what a switch cut short left: first learns from the cluster
    /// whether the switch was agreed, by having a report of this worker's
    /// own agreed and its view reach it. When the machine is on another
    /// worker now, it is the still copy and nothing is undone: false. Else
    /// every disk the storage server says is let go is taken back as it was,
    /// each net's packets come here again, and the other worker is told to
    /// forget the machine: true, and the machine may run on here.
    pub(super) async fn undo_half_switch(
        &mut self,
        id: &MachineId,
        wanted: &Machine,
    ) -> anyhow::Result<bool> {
        self.parts
            .cluster
            .decide(Change::Waiting {
                machine: id.clone(),
                why: Some(String::from(
                    "a move of it was cut short: it is taken back here",
                )),
            })
            .await
            .map_err(|refused| anyhow::anyhow!("the cluster did not hear of it: {refused}"))?;
        let node = self.node();
        let on = self
            .parts
            .cluster
            .state()
            .machines
            .get(id)
            .and_then(|machine| machine.on.clone());
        if on.as_ref() != Some(&node) {
            tracing::info!(%id, on = ?on, "a machine paused here whose switch was cut short is on another worker now: it is the still copy, and nothing is taken back");
            return Ok(false);
        }
        let released: Vec<VolumeName> = self.parts.link.heard.read(|heard| {
            wanted
                .disks
                .iter()
                .map(|disk| disk.volume.clone())
                .filter(|volume| heard.released.contains_key(volume))
                .collect()
        });
        if !released.is_empty() {
            self.resume_disks(&released).await?;
        }
        for (tap, address) in self.nets_of(id, wanted) {
            if let Err(error) = self.point(id, address, &Toward::Tap(tap)) {
                tracing::warn!(%id, %address, "the net's packets do not come here again: {error:#}");
            }
        }
        if let Some(to) = wanted.moving.clone().filter(|to| *to != node)
            && let Some(mut peer) = self.parts.cluster.peer(&to)
        {
            let (id, from) = (id.clone(), node.clone());
            tokio::spawn(async move {
                let forgotten = peer
                    .forget(crate::proto::ForgetRequest {
                        machine: id.0.clone(),
                        from: from.0,
                        ..Default::default()
                    })
                    .await;
                if let Err(status) = forgotten {
                    tracing::warn!(%id, %to, "the worker its move was going to did not forget it: {}", status.message());
                }
            });
        }
        tracing::info!(%id, disks = released.len(), "a switch cut short is undone: its disks are taken back and its packets come here; it runs on here");
        Ok(true)
    }
}
