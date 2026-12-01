use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use kvm_ioctls::VmFd;

use super::bus::{Device, lock};
use super::pci::Root;

pub const SIZE: u64 = 0x10;
pub const UP: u64 = 0x0;
pub const DOWN: u64 = 0x4;
pub const EJECTED: u64 = 0x8;
pub const EVENTS: u64 = 0xc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Generation = 1,
    Slots = 2,
    Processors = 4,
    Power = 8,
}

#[derive(Default)]
struct Pending {
    up: u32,
    down: u32,
    events: u32,
    ejected: u32,
}

pub struct Hotplug {
    pending: Mutex<Pending>,
    ejecting: Condvar,
    root: Arc<Mutex<Root>>,
    vm: Arc<VmFd>,
    line: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ejected {
    ByTheMachine,
    TakenAway,
}

fn bit(slot: usize) -> u32 {
    u32::try_from(slot)
        .ok()
        .and_then(|slot| 1u32.checked_shl(slot))
        .unwrap_or(0)
}

impl Hotplug {
    pub fn new(root: Arc<Mutex<Root>>, vm: Arc<VmFd>, line: u32) -> Self {
        Self {
            pending: Mutex::new(Pending::default()),
            ejecting: Condvar::new(),
            root,
            vm,
            line,
        }
    }

    pub fn raise(&self, event: Event) -> std::io::Result<()> {
        lock(&self.pending).events |= event as u32;
        self.vm.set_irq_line(self.line, true)?;
        self.vm.set_irq_line(self.line, false)?;
        Ok(())
    }

    pub fn plugged(&self, slot: usize) -> std::io::Result<()> {
        {
            let mut pending = lock(&self.pending);
            pending.up |= bit(slot);
            pending.ejected &= !bit(slot);
        }
        self.raise(Event::Slots)
    }

    pub fn eject(&self, slot: usize, patience: Duration) -> std::io::Result<Ejected> {
        lock(&self.pending).down |= bit(slot);
        self.raise(Event::Slots)?;
        let deadline = Instant::now() + patience;
        let mut pending = lock(&self.pending);
        while pending.ejected & bit(slot) == 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                pending.down &= !bit(slot);
                drop(pending);
                lock(&self.root).remove(slot);
                return Ok(Ejected::TakenAway);
            }
            pending = self
                .ejecting
                .wait_timeout(pending, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        pending.ejected &= !bit(slot);
        Ok(Ejected::ByTheMachine)
    }

    fn take(&self, which: impl FnOnce(&mut Pending) -> &mut u32) -> u32 {
        std::mem::take(which(&mut lock(&self.pending)))
    }

    fn ejected(&self, slots: u32) {
        let removed: Vec<usize> = (0..32).filter(|slot| slots & bit(*slot) != 0).collect();
        {
            let mut root = lock(&self.root);
            for slot in &removed {
                if root.remove(*slot).is_some() {
                    tracing::info!(slot, "the machine ejected a device");
                }
            }
        }
        lock(&self.pending).ejected |= slots;
        self.ejecting.notify_all();
    }
}

pub struct Registers(pub Arc<Hotplug>);

impl Device for Registers {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = match offset {
            UP => self.0.take(|pending| &mut pending.up),
            DOWN => self.0.take(|pending| &mut pending.down),
            EVENTS => self.0.take(|pending| &mut pending.events),
            _ => 0,
        };
        let bytes = value.to_le_bytes();
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = bytes.get(index).copied().unwrap_or(0);
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if offset == EJECTED {
            let mut bytes = [0; 4];
            for (slot, byte) in bytes.iter_mut().zip(data) {
                *slot = *byte;
            }
            self.0.ejected(u32::from_le_bytes(bytes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_is_one_bit() {
        assert_eq!(bit(0), 1);
        assert_eq!(bit(5), 32);
        assert_eq!(bit(31), 1 << 31);
        assert_eq!(bit(32), 0);
    }
}
