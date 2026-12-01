mod acpi;
mod boot;
mod cpu;
mod layout;
mod legacy;
mod state;

use std::sync::{Arc, Mutex};

use kvm_bindings::kvm_msi;
use kvm_ioctls::{Kvm, VcpuFd, VmFd};
use tokio::sync::mpsc::UnboundedSender;
use vm_memory::GuestMemoryMmap;

pub use layout::{COMEBACK, GENERATION, Stretch, ram};
pub use legacy::Clock;
pub use state::{Host, restore_chips, restore_processor, save_chips, save_processor};

pub const ARCHITECTURE: crate::proto::saved::Architecture =
    crate::proto::saved::Architecture::X8664;

use crate::fitting::Boot;
use crate::vm::Ending;
use crate::vm::bus::{Bus, Shared, shared};
use crate::vm::hotplug::{Event, Hotplug};
use crate::vm::pci::{self, Root, Window};

pub const SERIAL_INTERRUPT: u32 = layout::SERIAL_IRQ;
pub const EVENT_INTERRUPT: u32 = layout::EVENT_IRQ;
pub const HOTPLUG: u64 = layout::HOTPLUG;

pub fn create(vm: &VmFd) -> anyhow::Result<()> {
    vm.set_tss_address(0xfffb_d000)?;
    vm.create_irq_chip()?;
    Ok(())
}

const FIRST_PROCESSOR: u32 = layout::LAPIC as u32;
const NMI: u32 = 0b100 << 8;

pub fn tell(vm: &VmFd, hotplug: &Hotplug) -> anyhow::Result<()> {
    hotplug.raise(Event::Generation)?;
    vm.signal_msi(kvm_msi {
        address_lo: FIRST_PROCESSOR,
        data: NMI,
        ..Default::default()
    })?;
    Ok(())
}

pub fn windows(size: u64) -> Vec<(u64, u64)> {
    vec![
        (layout::MMIO32, layout::MMIO32_SIZE),
        (layout::mmio64(size), layout::MMIO64_SIZE),
    ]
}

pub fn assets(size: u64) -> u64 {
    layout::assets(size)
}

pub fn bars() -> u64 {
    layout::MMIO32
}

pub fn devices(
    ports: &mut Bus,
    memory: &mut Bus,
    size: u64,
    serial: Shared,
    root: &Arc<Mutex<Root>>,
    clock: Arc<Mutex<Clock>>,
    endings: &UnboundedSender<Ending>,
) {
    ports.insert(u64::from(layout::SERIAL), 8, serial);
    ports.insert(
        u64::from(layout::I8042),
        5,
        shared(legacy::Keyboard::new(endings.clone())),
    );
    ports.insert(
        u64::from(layout::POWER),
        3,
        shared(legacy::Power::new(endings.clone())),
    );
    ports.insert(u64::from(layout::CLOCK), 2, clock);
    let (ecam, configuration) = pci::devices(root);
    ports.insert(u64::from(layout::PCI_PORTS), 8, configuration);
    memory.insert(layout::ECAM, layout::ECAM_SIZE, ecam);
    for (base, length) in windows(size) {
        memory.insert(
            base,
            length,
            shared(Window {
                root: root.clone(),
                base,
            }),
        );
    }
}

pub fn boot(memory: &GuestMemoryMmap, size: u64, cpus: u8, how: &Boot) -> anyhow::Result<u64> {
    let Boot::Kernel {
        kernel,
        command_line,
        initramfs,
    } = how
    else {
        anyhow::bail!("booting by firmware is not built");
    };
    acpi::write(memory, size, cpus)?;
    let entry = boot::load(
        memory,
        size,
        &boot::Kernel {
            kernel,
            command_line,
            initramfs: initramfs.as_ref(),
        },
    )?;
    cpu::long_mode(memory)?;
    Ok(entry)
}

pub fn processor(kvm: &Kvm, vcpu: &VcpuFd, id: u8, count: u8, entry: u64) -> anyhow::Result<()> {
    vcpu.set_cpuid2(&cpu::cpuid(kvm, u32::from(id), u32::from(count))?)?;
    cpu::msrs(vcpu)?;
    cpu::registers(vcpu, entry)?;
    cpu::local_interrupts(vcpu)?;
    Ok(())
}
