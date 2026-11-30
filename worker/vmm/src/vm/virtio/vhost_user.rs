use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use vhost::vhost_user::message::VhostUserConfigFlags;
use vhost::vhost_user::{
    Frontend, VhostUserFrontend, VhostUserProtocolFeatures, VhostUserVirtioFeatures,
};
use vhost::{VhostBackend, VringConfigData};
use virtio_queue::{Queue, QueueT};
use vm_memory::{GuestAddress, GuestMemoryBackend, GuestMemoryMmap};

use super::{
    Activation, Backend, Position, Positions, RING_EVENT_IDX, RING_INDIRECT_DESC, VERSION_1,
};
use crate::storage::Lease;
use crate::vm::memory;

const QUEUE_SIZE: u16 = 256;
const CONFIG_SIZE: usize = 60;
const NUM_QUEUES: usize = 34;
const PATIENCE: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_millis(50);
const PROTOCOL_FEATURES: u64 = VhostUserVirtioFeatures::PROTOCOL_FEATURES.bits();

const BLOCK_FEATURES: u64 = (1 << 1)
    | (1 << 2)
    | (1 << 4)
    | (1 << 5)
    | (1 << 6)
    | (1 << 9)
    | (1 << 10)
    | (1 << 11)
    | (1 << 12)
    | (1 << 13)
    | (1 << 14);

pub struct VhostUserBlock {
    frontend: Frontend,
    features: u64,
    queues: u16,
    config: [u8; CONFIG_SIZE],
    started: Vec<usize>,
    lease: Lease,
}

fn connect(socket: &Path) -> anyhow::Result<UnixStream> {
    let started = Instant::now();
    loop {
        match UnixStream::connect(socket) {
            Ok(stream) => return Ok(stream),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) && started.elapsed() < PATIENCE =>
            {
                std::thread::sleep(RETRY);
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("cannot connect to {}", socket.display()));
            }
        }
    }
}

fn host_address(memory: &GuestMemoryMmap, address: u64) -> anyhow::Result<u64> {
    let pointer = memory
        .get_host_address(GuestAddress(address))
        .with_context(|| format!("a queue at {address:#x} lies outside the machine's memory"))?;
    Ok(pointer.addr() as u64)
}

fn ring(memory: &GuestMemoryMmap, queue: &Queue) -> anyhow::Result<VringConfigData> {
    Ok(VringConfigData {
        queue_max_size: queue.max_size(),
        queue_size: queue.size(),
        flags: 0,
        desc_table_addr: host_address(memory, queue.desc_table())?,
        used_ring_addr: host_address(memory, queue.used_ring())?,
        avail_ring_addr: host_address(memory, queue.avail_ring())?,
        log_addr: None,
    })
}

impl VhostUserBlock {
    pub fn new(lease: Lease, cpus: u16) -> anyhow::Result<Self> {
        let volume = lease.volume().clone();
        let stream = connect(lease.socket())?;
        let mut frontend = Frontend::from_stream(stream, 1);
        frontend.set_owner()?;
        let offered = frontend.get_features()?;
        anyhow::ensure!(
            offered & PROTOCOL_FEATURES != 0,
            "the storage server's backend for {volume} offers no protocol features"
        );
        let protocol = frontend.get_protocol_features()?;
        anyhow::ensure!(
            protocol.contains(VhostUserProtocolFeatures::CONFIG),
            "the storage server's backend for {volume} does not give its configuration"
        );
        let wanted = protocol
            & (VhostUserProtocolFeatures::MQ
                | VhostUserProtocolFeatures::CONFIG
                | VhostUserProtocolFeatures::REPLY_ACK);
        frontend.set_protocol_features(wanted)?;
        let most = if wanted.contains(VhostUserProtocolFeatures::MQ) {
            frontend.get_queue_num()?
        } else {
            1
        };
        let queues = u16::try_from(most.min(u64::from(cpus)).max(1))?;
        let (_, payload) = frontend.get_config(
            0,
            CONFIG_SIZE as u32,
            VhostUserConfigFlags::empty(),
            &[0; CONFIG_SIZE],
        )?;
        let mut config = [0; CONFIG_SIZE];
        let length = payload.len().min(CONFIG_SIZE);
        config[..length].copy_from_slice(&payload[..length]);
        config[NUM_QUEUES..NUM_QUEUES + 2].copy_from_slice(&queues.to_le_bytes());
        let features = offered & (VERSION_1 | RING_EVENT_IDX | RING_INDIRECT_DESC | BLOCK_FEATURES);
        tracing::debug!(%volume, queues, features = format_args!("{features:#x}"), "the storage server serves a block");
        Ok(Self {
            frontend,
            features,
            queues,
            config,
            started: Vec::new(),
            lease,
        })
    }

    fn stop(&mut self) -> anyhow::Result<Positions> {
        let mut positions = vec![None; usize::from(self.queues)];
        for index in std::mem::take(&mut self.started) {
            let next = self.frontend.get_vring_base(index)?;
            if let Some(position) = positions.get_mut(index) {
                *position = Some(Position::settled(u16::try_from(next)?));
            }
        }
        Ok(positions)
    }
}

impl Backend for VhostUserBlock {
    fn id(&self) -> u16 {
        2
    }

    fn class(&self) -> u32 {
        0x01_80_00
    }

    fn features(&self) -> u64 {
        self.features
    }

    fn queues(&self) -> u16 {
        self.queues
    }

    fn queue_size(&self) -> u16 {
        QUEUE_SIZE
    }

    fn read_config(&self, offset: u64, data: &mut [u8]) {
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = usize::try_from(offset)
                .ok()
                .and_then(|offset| self.config.get(offset + index))
                .copied()
                .unwrap_or(0);
        }
    }

    fn activate(&mut self, activation: Activation) -> anyhow::Result<()> {
        self.stop()?;
        let memory = &activation.memory;
        self.frontend
            .set_features(activation.features | PROTOCOL_FEATURES)?;
        self.frontend.set_mem_table(&memory::shared(memory))?;
        for (index, active) in activation.queues.iter().enumerate() {
            let Some(active) = active else {
                continue;
            };
            let queue = &active.queue;
            self.frontend.set_vring_num(index, queue.size())?;
            self.frontend.set_vring_addr(index, &ring(memory, queue)?)?;
            self.frontend.set_vring_base(index, queue.next_avail())?;
            if let Some(event) = active.interrupt.event() {
                self.frontend.set_vring_call(index, event)?;
            }
            self.frontend.set_vring_kick(index, &active.kick)?;
            self.frontend.set_vring_enable(index, true)?;
            self.started.push(index);
            active.kick.write(1)?;
        }
        Ok(())
    }

    fn quiesce(&mut self) -> anyhow::Result<Positions> {
        self.stop()
    }

    fn reset(&mut self) {
        if let Err(error) = self.stop() {
            tracing::warn!(volume = %self.lease.volume(), error = format!("{error:#}"), "cannot stop a block's queues");
        }
    }
}
