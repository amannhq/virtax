//! What reading a machine's connections and carrying them cost, for N flows
//! of the machine among M flows of other machines: read as the network reads
//! them today (a call per key, over the whole maps) and with batch lookups.
//! A measurement: it prints its figures and asserts only that both reads
//! find the same flows. ./check runs the ignored tests, so it runs only with
//! VIRTAX_FLOWS_COST=1:
//! cargo test --release -p virtax-network --lib --no-run, then
//! sudo VIRTAX_FLOWS_COST=1 <test binary> --ignored --nocapture tests::flows_cost

use std::os::fd::{AsFd, AsRawFd};
use std::time::Instant;

use super::*;
use crate::entries;
use crate::model::{Connections, OutsideFlow, PublicFlow};

const MACHINE: Ipv4Addr = Ipv4Addr::new(10, 1, 2, 3);
const BPF_MAP_LOOKUP_BATCH: libc::c_long = 24;

fn key(machine: Ipv4Addr, n: u32, protocol: u8) -> maps::FlowKey {
    let caller = 0x0a00_0000 | (n >> 16);
    maps::FlowKey {
        machine: machine.octets(),
        caller: caller.to_be_bytes(),
        machine_port: 80u16.to_be_bytes(),
        caller_port: u16::try_from(n & 0xffff).expect("16 bits").to_be_bytes(),
        protocol,
        _pad: [0; 3],
    }
}

fn other(n: u32) -> Ipv4Addr {
    Ipv4Addr::from(0x0a40_0000 | (n % 50_000))
}

/// Fills FLOWS with `mine` public flows of the machine and OPENED with as
/// many outside ones, and both with `others` flows of other machines.
fn fill(network: &mut Network, mine: u32, others: u32) {
    let mut flows =
        table::<maps::FlowKey, maps::Through>(&mut network.ebpf, names::FLOWS).expect("FLOWS");
    for n in 0..mine {
        flows
            .insert(
                &key(MACHINE, n, maps::protocol::TCP),
                &maps::Through {
                    ingress: INGRESS.octets(),
                },
                0,
            )
            .expect("inserted");
    }
    for n in 0..others {
        flows
            .insert(
                &key(other(n), n, maps::protocol::TCP),
                &maps::Through {
                    ingress: INGRESS.octets(),
                },
                0,
            )
            .expect("inserted");
    }
    let mut opened = table::<maps::FlowKey, u64>(&mut network.ebpf, names::OPENED).expect("OPENED");
    for n in 0..mine {
        opened
            .insert(&key(MACHINE, n, maps::protocol::UDP), &1, 0)
            .expect("inserted");
    }
    for n in 0..others {
        opened
            .insert(&key(other(n), n, maps::protocol::UDP), &1, 0)
            .expect("inserted");
    }
}

/// Every key of map `name` whose machine is `machine`, read with batch
/// lookups of up to 4,096 entries a call.
fn batch_keys(
    network: &Network,
    name: &str,
    value_size: usize,
    machine: Ipv4Addr,
) -> Vec<maps::FlowKey> {
    let map = network.ebpf.map(name).expect("the map");
    let aya::maps::Map::LruHashMap(data) = map else {
        panic!("{name} is an LRU hash map");
    };
    let fd = data.fd().as_fd().as_raw_fd();
    const CHUNK: usize = 4096;
    let mut keys = vec![
        maps::FlowKey {
            machine: [0; 4],
            caller: [0; 4],
            machine_port: [0; 2],
            caller_port: [0; 2],
            protocol: 0,
            _pad: [0; 3]
        };
        CHUNK
    ];
    let mut values = vec![0u8; value_size * CHUNK];
    let mut token_in: u64 = 0;
    let mut token_out: u64 = 0;
    let mut first = true;
    let mut found = Vec::new();
    loop {
        #[repr(C)]
        struct Batch {
            in_batch: u64,
            out_batch: u64,
            keys: u64,
            values: u64,
            count: u32,
            map_fd: u32,
            elem_flags: u64,
            flags: u64,
        }
        let mut attr = [0u8; 128];
        let batch = Batch {
            in_batch: if first {
                0
            } else {
                (&raw const token_in) as u64
            },
            out_batch: (&raw mut token_out) as u64,
            keys: keys.as_mut_ptr() as u64,
            values: values.as_mut_ptr() as u64,
            count: CHUNK as u32,
            map_fd: fd as u32,
            elem_flags: 0,
            flags: 0,
        };
        // SAFETY: Batch is plain integers and fits in the 128 bytes of attr.
        unsafe { std::ptr::write_unaligned(attr.as_mut_ptr().cast::<Batch>(), batch) };
        // SAFETY: attr is a bpf_attr for BPF_MAP_LOOKUP_BATCH whose buffers live through the call.
        let result = unsafe {
            libc::syscall(
                libc::SYS_bpf,
                BPF_MAP_LOOKUP_BATCH,
                attr.as_mut_ptr(),
                attr.len() as u32,
            )
        };
        let error = io::Error::last_os_error();
        // SAFETY: the kernel wrote count back into attr where Batch has it.
        let count =
            unsafe { std::ptr::read_unaligned(attr.as_ptr().cast::<Batch>()) }.count as usize;
        found.extend(
            keys[..count]
                .iter()
                .filter(|key| key.machine == machine.octets())
                .copied(),
        );
        if result < 0 {
            assert_eq!(
                error.raw_os_error(),
                Some(libc::ENOENT),
                "the batch lookup of {name} fails: {error}"
            );
            break;
        }
        token_in = token_out;
        first = false;
    }
    found
}

fn connections_of(mine: u32, left_behind_idle: Duration, underlay: Ipv4Addr) -> Connections {
    let flow = |n, protocol| entries::flow(&key(MACHINE, n, protocol)).expect("a flow");
    Connections {
        public: (0..mine)
            .map(|n| PublicFlow {
                flow: flow(n, maps::protocol::TCP),
                ingress: INGRESS,
                answers: None,
            })
            .collect(),
        outside: (0..mine)
            .map(|n| OutsideFlow {
                flow: flow(n, maps::protocol::UDP),
                card_of: underlay,
                idle: left_behind_idle,
                left: None,
            })
            .collect::<Vec<_>>(),
    }
}

#[test]
#[ignore = "a measurement (VIRTAX_FLOWS_COST=1); needs CAP_NET_ADMIN and CAP_BPF"]
fn what_reading_and_carrying_a_machines_connections_cost() {
    if std::env::var_os("VIRTAX_FLOWS_COST").is_none() {
        eprintln!("a measurement: VIRTAX_FLOWS_COST=1 runs it");
        return;
    }
    for others in [0u32, 30_000, 100_000] {
        for total in [1_000u32, 3_000, 10_000] {
            let mine = total / 2;
            let figures = isolated("flows-cost", |settings| {
                let underlay = settings.underlay;
                let mut network = Network::open(settings).expect("the network opens");
                fill(&mut network, mine, others);
                let started = Instant::now();
                let read = network.connections(MACHINE).expect("the connections");
                let today = started.elapsed();
                assert_eq!(read.public.len() + read.outside.len(), total as usize);
                let started = Instant::now();
                let public = batch_keys(&network, names::FLOWS, 4, MACHINE);
                let outside = batch_keys(&network, names::OPENED, 8, MACHINE);
                let left = batch_keys(&network, names::LEFT, 16, MACHINE);
                let batched = started.elapsed();
                assert_eq!(public.len() + outside.len() + left.len(), total as usize);

                let mut receiving =
                    table::<maps::FlowKey, maps::Through>(&mut network.ebpf, names::FLOWS)
                        .expect("FLOWS");
                for n in 0..mine {
                    receiving
                        .remove(&key(MACHINE, n, maps::protocol::TCP))
                        .expect("removed");
                }
                let mut opened =
                    table::<maps::FlowKey, u64>(&mut network.ebpf, names::OPENED).expect("OPENED");
                for n in 0..mine {
                    opened
                        .remove(&key(MACHINE, n, maps::protocol::UDP))
                        .expect("removed");
                }
                let connections = connections_of(mine, Duration::ZERO, underlay);
                let started = Instant::now();
                network
                    .carry_for(&[MACHINE], &connections, Duration::from_secs(30))
                    .expect("carried");
                let carried = started.elapsed();
                (today, batched, carried)
            });
            println!(
                "flows of the machine {total:>6} (others in each map {others:>6}): connections today {:>8.1} ms, batch lookups {:>7.1} ms, carry_for {:>8.1} ms",
                figures.0.as_secs_f64() * 1000.0,
                figures.1.as_secs_f64() * 1000.0,
                figures.2.as_secs_f64() * 1000.0
            );
        }
    }
}
