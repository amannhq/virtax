//! What a device does with a ring the guest wrote that it cannot follow.

use std::num::Wrapping;
use std::sync::atomic::Ordering;

use virtio_queue::{Queue, QueueT};
use vm_memory::GuestMemory;

/// Whether the queue can take requests from the ring the guest wrote: no more
/// of them said to wait than the ring holds. A ring that says more is broken:
/// that is said once, the queue is made not ready, and it takes nothing more
/// until the driver sets the device up again, so that a guest cannot have the
/// vmm spin on it.
pub fn reachable<M: GuestMemory + ?Sized>(queue: &mut Queue, memory: &M) -> bool {
    if !queue.ready() {
        return false;
    }
    let Ok(Wrapping(available)) = queue.avail_idx(memory, Ordering::Acquire) else {
        return true;
    };
    let next = queue.next_avail();
    let waiting = available.wrapping_sub(next);
    let size = queue.size();
    if waiting <= size {
        return true;
    }
    tracing::error!(
        available,
        next,
        waiting,
        size,
        "a queue's ring says more requests wait than it holds; the queue takes nothing more until the device is set up again"
    );
    queue.set_ready(false);
    false
}

#[cfg(test)]
#[path = "ring_tests.rs"]
mod tests;
