//! A device whose link to its backend breaks while the machine runs is
//! joined again as soon as the backend can be had, however long that takes,
//! and the waiting is never done under the PCI root's lock: the machine's
//! processors take that lock on every PCI access.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use vm_memory::GuestAddress;

use super::*;
use virtio::{Activation, Position, Positions};

/// How long the backend's join waits for it before it gives up, as a
/// vhost-user block waits for its storage server's socket.
const PATIENCE: Duration = Duration::from_millis(600);

/// A backend that is away while `away`: joining it then waits its patience
/// and fails, as a block's does while its storage server is down.
struct Away {
    away: Arc<AtomicBool>,
    activated: Arc<AtomicUsize>,
    changes: Arc<Mutex<Option<Changes>>>,
}

fn wait_out(away: &AtomicBool) -> anyhow::Result<()> {
    if away.load(Ordering::SeqCst) {
        std::thread::sleep(PATIENCE);
        anyhow::bail!("the backend is away");
    }
    Ok(())
}

impl Backend for Away {
    fn id(&self) -> u16 {
        2
    }
    fn class(&self) -> u32 {
        0x01_8000
    }
    fn features(&self) -> u64 {
        1 << 32
    }
    fn queues(&self) -> u16 {
        1
    }
    fn queue_size(&self) -> u16 {
        256
    }
    fn read_config(&self, _offset: u64, data: &mut [u8]) {
        data.fill(0);
    }
    fn activate(&mut self, _activation: Activation) -> anyhow::Result<()> {
        wait_out(&self.away)?;
        self.activated.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn quiesce(&mut self) -> anyhow::Result<Positions> {
        Ok(vec![Some(Position::settled(0))])
    }
    fn reset(&mut self) {}
    fn watch(&mut self, changes: Changes) {
        *lock(&self.changes) = Some(changes);
    }
    fn rejoiner(&self) -> Option<virtio::Rejoin> {
        let away = self.away.clone();
        Some(Arc::new(move || wait_out(&away)))
    }
}

/// Starts the device in `slot` as a driver does: one queue, then DRIVER_OK.
fn started(root: &Mutex<pci::Root>, slot: usize) {
    let mut root = lock(root);
    let function = root
        .functions()
        .nth(slot - 1)
        .expect("the device is placed");
    let mut write = |offset: u64, value: u32| function.bar_write(offset, &value.to_le_bytes());
    write(0x14, 1 | 2);
    write(0x14, 1 | 2 | 8);
    write(0x16, 0);
    write(0x18, 16);
    write(0x20, 0x1000);
    write(0x24, 0);
    write(0x28, 0x2000);
    write(0x30, 0x3000);
    write(0x1c, 1);
    write(0x14, 1 | 2 | 8 | 4);
}

#[test]
#[cfg(target_arch = "x86_64")]
#[ignore = "needs /dev/kvm"]
fn a_running_device_whose_backend_is_away_past_its_patience_is_joined_again_off_the_lock() {
    let kvm = Kvm::new().expect("KVM");
    let vm = kvm.create_vm().expect("a VM");
    vm.create_irq_chip().expect("an interrupt chip");
    let maker = Maker {
        routes: Arc::new(Routes::new(Arc::new(vm)).expect("routes")),
        windows: Arc::new(Windows(Vec::new())),
        guest: vm_memory::GuestMemoryMmap::from_ranges(&[(GuestAddress(0), 1 << 20)])
            .expect("memory"),
        root: Arc::new(Mutex::new(pci::Root::new())),
        cpus: 1,
    };
    let (away, activated, changes) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(Mutex::new(None)),
    );
    let slot = lock(&maker.root).free().expect("a free slot");
    maker
        .place(
            slot,
            Label {
                kind: saved::Kind::Block,
                name: "root".into(),
            },
            Box::new(Away {
                away: away.clone(),
                activated: activated.clone(),
                changes: changes.clone(),
            }),
        )
        .expect("placed");
    started(&maker.root, slot);
    assert_eq!(activated.load(Ordering::SeqCst), 1);

    away.store(true, Ordering::SeqCst);
    let changes = lock(&changes).clone().expect("the device is watched");
    let breaking = std::thread::spawn(move || changes.broken());
    let outage = Instant::now();
    let mut longest = Duration::ZERO;
    while outage.elapsed() < PATIENCE * 4 {
        let asked = Instant::now();
        drop(lock(&maker.root));
        longest = longest.max(asked.elapsed());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        longest < PATIENCE / 4,
        "a processor waited {longest:?} for the PCI root while the backend was away"
    );

    assert_eq!(
        lock(&maker.root).lost(),
        ["root"],
        "while its backend is away the device is lost, so that a resume meanwhile is refused"
    );

    away.store(false, Ordering::SeqCst);
    let back = Instant::now();
    while activated.load(Ordering::SeqCst) < 2 || !lock(&maker.root).lost().is_empty() {
        assert!(
            back.elapsed() < Duration::from_secs(10),
            "the device is not joined again once its backend is back: lost {:?}",
            lock(&maker.root).lost()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    breaking.join().expect("the break is mended");
}
