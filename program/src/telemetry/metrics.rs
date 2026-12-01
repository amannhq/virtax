pub mod spans {
    pub const MACHINE_START: &str = "virtax.machine.start";
    pub const MACHINE_CARRY_ON: &str = "virtax.machine.carry_on";
    pub const MACHINE_STOP: &str = "virtax.machine.stop";
    pub const MACHINE_PAUSE: &str = "virtax.machine.pause";
    pub const MACHINE_RESUME: &str = "virtax.machine.resume";
    pub const MACHINE_HIBERNATE: &str = "virtax.machine.hibernate";
    pub const MACHINE_CAPTURE: &str = "virtax.machine.capture";
    pub const MACHINE_MOVE: &str = "virtax.machine.move";
    pub const MACHINE_ALTER: &str = "virtax.machine.alter";
    pub const DISK_MAKE: &str = "virtax.disk.make";
    pub const STORAGE_ORDER: &str = "virtax.storage.order";
    pub const CERTIFICATE_OBTAIN: &str = "virtax.certificate.obtain";
    pub const NODE_DRAIN: &str = "virtax.node.drain";
}

pub mod worker {
    pub const CPU_BUSY: &str = "virtax.worker.cpu.busy";
    pub const LOAD: &str = "virtax.worker.load";
    pub const MEMORY_TOTAL: &str = "virtax.worker.memory.total";
    pub const MEMORY_IN_USE: &str = "virtax.worker.memory.in_use";
    pub const MEMORY_RECLAIMABLE: &str = "virtax.worker.memory.reclaimable";
    pub const MEMORY_PUT_AWAY: &str = "virtax.worker.memory.put_away";
    pub const MEMORY_PUT_AWAY_ROOM: &str = "virtax.worker.memory.put_away_room";
    pub const MACHINES: &str = "virtax.worker.machines";
    pub const VMM_START_DURATION: &str = "virtax.vmm.start.duration";
    pub const MACHINE_BEGIN_DURATION: &str = "virtax.machine.begin.duration";
    pub const IMAGE_CONVERT_DURATION: &str = "virtax.image.convert.duration";
}

pub mod storage {
    pub const CHUNK_FETCH_BYTES: &str = "virtax.storage.chunk.fetch.bytes";
    pub const CHUNK_FETCH_DURATION: &str = "virtax.storage.chunk.fetch.duration";
    pub const CHUNK_PUSH_BYTES: &str = "virtax.storage.chunk.push.bytes";
    pub const CHUNK_PUSH_DURATION: &str = "virtax.storage.chunk.push.duration";
    pub const VOLUMES_OPEN: &str = "virtax.storage.volumes.open";
}

pub mod raft {
    pub const TERM: &str = "virtax.raft.term";
    pub const IS_LEADER: &str = "virtax.raft.is_leader";
    pub const LOG_INDEX: &str = "virtax.raft.log.index";
    pub const APPLIED_INDEX: &str = "virtax.raft.applied.index";
    pub const REPLICATION_LAG: &str = "virtax.raft.replication.lag";
}

pub mod ingress {
    pub const CONNECTIONS_ACTIVE: &str = "virtax.ingress.connections.active";
    pub const DNS_QUERIES: &str = "virtax.ingress.dns.queries";
    pub const DNS_DURATION: &str = "virtax.ingress.dns.duration";
}

pub mod rpc {
    pub const SERVER_DURATION: &str = "rpc.server.duration";
    pub const SERVER_CALL_COUNT: &str = "rpc.server.call.count";
    pub const CLIENT_DURATION: &str = "rpc.client.duration";
    pub const CLIENT_CALL_COUNT: &str = "rpc.client.call.count";
    pub const HTTP_SERVER_DURATION: &str = "http.server.request.duration";
    pub const HTTP_SERVER_COUNT: &str = "http.server.request.count";
}
