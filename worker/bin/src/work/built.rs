//! How a moving machine is built where it runs now, as its vmm says, for the
//! worker it moves to: what that worker prepares a vmm as ahead of the switch.

use super::{ASKING, Cluster, Hand, Processes, vmm};

impl<C: Cluster, P: Processes> Hand<C, P> {
    /// How this worker's vmm has the machine built, or none when it does not
    /// say: the worker it moves to then takes and starts it at the carry-on.
    pub(super) async fn as_built(&mut self) -> Option<virtax_vmm::AsBuilt> {
        let running = self.running.as_mut()?;
        let asked = tokio::time::timeout(ASKING, running.orders.holding(vmm::HoldingRequest {}));
        let built = match asked.await {
            Ok(Ok(answer)) => match answer.into_inner().holding {
                Some(vmm::holding_answer::Holding::Busy(busy)) => busy.built.map(|built| *built),
                Some(vmm::holding_answer::Holding::Spare(_)) | None => None,
            },
            Ok(Err(status)) => {
                tracing::warn!(status = %status.message(), "the vmm does not say how its machine is built; the worker it moves to takes and starts it");
                None
            }
            Err(_) => {
                tracing::warn!(
                    "the vmm does not answer how its machine is built; the worker it moves to takes and starts it"
                );
                None
            }
        };
        if let Some(built) = &built {
            tracing::info!(
                memory = built.memory,
                room_cpus = built.room_cpus,
                room_memory = built.room_memory,
                queues = built.queues,
                present = ?built.present,
                blocks = built.blocks.len(),
                "the machine is built so here; the worker it moves to builds its vmm ahead the same"
            );
        }
        built
    }
}
