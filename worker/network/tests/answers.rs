//! Public ports whose answers leave from the worker: the ingress node names
//! the public port in the Geneve option, the worker keeps it for the flow
//! when the port's address lies in its own ranges whose answers leave from
//! it, and sends the machine's answers out of its own card under it.

mod bench;

use aya::Pod;
use aya::maps::PerCpuArray;
use bench::{
    Bench, CALLER, CALLER_HARDWARE, CALLER_PORT, CARD, CARD_HARDWARE, DEVICE, GUARDED_PORT,
    INGRESS, MACHINE, MACHINE_PORT, OTHER_PUBLIC, OTHER_WORKER, PUBLIC, Run, SAME_TARGET_PORT,
    Transport, UNREACHABLE, WORKER, answer, array, call, checksums_right, hash, outside_network,
    port_key, wrapped_call,
};
use virtax_network_maps::{
    Address, Back, Block, Blocks, FlowKey, MOST_BLOCKS, PortKey, names, option, protocol, reason,
    wrapped,
};

const REDIRECTED: i32 = 7;

const UDP: Transport = Transport::Udp { checksummed: true };
const BARE_UDP: Transport = Transport::Udp { checksummed: false };

/// The public option as the ingress node's program leaves it in its slot.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PublicOption {
    class: [u8; 2],
    kind: u8,
    words: u8,
    address: Address,
    port: [u8; 2],
    pad: [u8; 2],
}

// SAFETY: repr(C), bytes only, every padding byte a named field.
unsafe impl Pod for PublicOption {}

fn option_for(port: u16) -> PublicOption {
    PublicOption {
        class: option::CLASS.to_be_bytes(),
        kind: option::PUBLIC,
        words: option::PUBLIC_WORDS,
        address: PUBLIC,
        port: port.to_be_bytes(),
        pad: [0; 2],
    }
}

fn block(address: Address, prefix: u32) -> Block {
    Block {
        address,
        mask: (u32::MAX << (32 - prefix)).to_be_bytes(),
    }
}

fn flow(transport: Transport, caller: (Address, u16)) -> FlowKey {
    FlowKey {
        machine: MACHINE,
        caller: caller.0,
        machine_port: MACHINE_PORT.to_be_bytes(),
        caller_port: caller.1.to_be_bytes(),
        protocol: transport.protocol(),
        _pad: [0; 3],
    }
}

impl Bench {
    /// Has the ingress node's public port `port` at [`PUBLIC`] have its
    /// answers leave from the worker.
    fn answers_leave_from_the_worker(&mut self, port: u16, protocol: u8) {
        hash::<PortKey, u8>(&mut self.edge, names::FROM_WORKER)
            .insert(&port_key(PUBLIC, port, protocol), &1, 0)
            .expect("from the worker");
    }

    /// Has the worker's own ranges whose answers leave from it be `blocks`.
    fn answered_from(&mut self, given: &[Block]) {
        let mut blocks = Blocks {
            count: u8::try_from(given.len()).expect("few blocks"),
            _pad: [0; 3],
            blocks: [Block {
                address: [0; 4],
                mask: [0; 4],
            }; MOST_BLOCKS],
        };
        blocks.blocks[..given.len()].copy_from_slice(given);
        array(&mut self.worker, names::ANSWERED_FROM)
            .set(0, &blocks, 0)
            .expect("answered from");
    }

    fn option(&mut self) -> Option<PublicOption> {
        let slots = PerCpuArray::<_, PublicOption>::try_from(
            self.edge
                .map_mut("VIRTAX_OPTION")
                .expect("the option's slot"),
        )
        .expect("per processor");
        slots
            .get(&0, 0)
            .expect("the slot")
            .iter()
            .copied()
            .find(|slot| *slot != PublicOption::default())
    }

    fn clear_option(&mut self) {
        let mut slots = PerCpuArray::<_, PublicOption>::try_from(
            self.edge
                .map_mut("VIRTAX_OPTION")
                .expect("the option's slot"),
        )
        .expect("per processor");
        let cpus = aya::util::nr_cpus().expect("the processors");
        let empty = aya::maps::PerCpuValues::try_from(vec![
            PublicOption::default();
            usize::try_from(cpus.get())
                .expect("a count")
        ])
        .expect("a value per processor");
        slots.set(0, empty, 0).expect("cleared");
    }

    fn answer_kept(&mut self, flow: &FlowKey) -> Option<Back> {
        hash::<FlowKey, Back>(&mut self.worker, names::ANSWERS)
            .get(flow, 0)
            .ok()
    }

    fn not_ours(&mut self) -> u64 {
        let counts = PerCpuArray::<_, u64>::try_from(
            self.worker.map(names::DROPS).expect("the drops' counts"),
        )
        .expect("per processor");
        counts
            .get(&reason::ANSWER_NOT_OURS, 0)
            .expect("the count")
            .iter()
            .sum()
    }

    /// The ingress node wraps a call from `caller` to the worker, naming
    /// the public port `public`, as for a port whose answers leave from the
    /// worker.
    fn wrapped_naming(
        &mut self,
        transport: Transport,
        caller: (Address, u16),
        public: (Address, u16),
    ) -> Run {
        self.sent_to_the_worker(
            &wrapped_call(transport, caller),
            INGRESS,
            wrapped::PUBLIC,
            [0; 4],
            public,
        )
    }
}

fn assert_delivered(run: &Run) {
    assert_eq!(run.action, REDIRECTED, "{:?}", run.trace);
    assert_eq!(run.trace.ifindex, bench::MACHINE_TAP);
}

fn assert_left_from_the_worker(run: &Run, transport: Transport, under: u16, to: (Address, u16)) {
    assert_eq!(run.action, REDIRECTED, "{:?}", run.trace);
    assert_eq!(run.trace.ifindex, CARD, "out of the worker's card");
    assert_eq!(run.trace.wrapped, 0, "not wrapped");
    assert_eq!(run.packet[..6], CALLER_HARDWARE);
    assert_eq!(run.packet[6..12], CARD_HARDWARE);
    assert_eq!(run.packet[26..30], PUBLIC, "under the public address");
    assert_eq!(run.packet[30..34], to.0);
    assert_eq!(
        run.packet[34..36],
        under.to_be_bytes(),
        "under the public port"
    );
    assert_eq!(run.packet[36..38], to.1.to_be_bytes());
    assert!(checksums_right(&run.packet), "checksums stay right");
    if let Transport::Udp { checksummed: false } = transport {
        assert_eq!(
            run.packet[40..42],
            [0, 0],
            "a datagram without a checksum stays without"
        );
    }
}

fn assert_through_the_ingress_node(run: &Run, sent: &[u8]) {
    assert_eq!(run.action, REDIRECTED, "{:?}", run.trace);
    assert_eq!(run.trace.remote, INGRESS);
    assert_eq!(run.trace.wrapped, wrapped::PUBLIC);
    assert_eq!(run.packet, sent, "untouched");
}

#[test]
#[ignore = "needs CAP_BPF: ./check runs it with sudo"]
fn the_ingress_node_names_the_public_port_only_for_ports_whose_answers_leave_from_the_worker() {
    let mut bench = Bench::new();
    let mut before = Bench::new();
    bench.answers_leave_from_the_worker(GUARDED_PORT, protocol::TCP);
    bench.answers_leave_from_the_worker(SAME_TARGET_PORT, protocol::TCP);
    for port in [GUARDED_PORT, SAME_TARGET_PORT] {
        let packet = call(Transport::Tcp, (CALLER, CALLER_PORT), (PUBLIC, port));
        bench.clear_option();
        let run = bench.at_the_edge(&packet);
        assert_eq!(bench.option(), Some(option_for(port)), "port {port}");
        assert_eq!(
            run,
            before.at_the_edge(&packet),
            "the packet goes to the worker as it does when its answers go back through this node"
        );
    }
    bench.clear_option();
    let run = bench.at_the_edge(&call(UDP, (CALLER, CALLER_PORT), (PUBLIC, GUARDED_PORT)));
    assert_eq!(run.action, REDIRECTED);
    assert_eq!(bench.option(), None, "the UDP port says nothing");
}

#[test]
#[ignore = "needs CAP_BPF: ./check runs it with sudo"]
fn an_answer_leaves_from_the_worker_under_the_public_port_its_call_came_to() {
    outside_network();
    let mut bench = Bench::new();
    bench.answered_from(&[block(PUBLIC, 32)]);
    for (transport, caller_port) in [(Transport::Tcp, 40000), (UDP, 40001), (BARE_UDP, 40002)] {
        let caller = (CALLER, caller_port);
        assert_delivered(&bench.wrapped_naming(transport, caller, (PUBLIC, GUARDED_PORT)));
        let run = bench.sent_by_the_machine(&answer(transport, MACHINE_PORT, caller));
        assert_left_from_the_worker(&run, transport, GUARDED_PORT, caller);
    }
}

#[test]
#[ignore = "needs CAP_BPF: ./check runs it with sudo"]
fn two_public_ports_to_one_machine_port_each_answer_under_their_own() {
    outside_network();
    let mut bench = Bench::new();
    bench.answered_from(&[block(PUBLIC, 32)]);
    let first = (CALLER, 40000);
    let second = (CALLER, 40001);
    bench.wrapped_naming(Transport::Tcp, first, (PUBLIC, GUARDED_PORT));
    bench.wrapped_naming(Transport::Tcp, second, (PUBLIC, SAME_TARGET_PORT));
    let run = bench.sent_by_the_machine(&answer(Transport::Tcp, MACHINE_PORT, first));
    assert_left_from_the_worker(&run, Transport::Tcp, GUARDED_PORT, first);
    let run = bench.sent_by_the_machine(&answer(Transport::Tcp, MACHINE_PORT, second));
    assert_left_from_the_worker(&run, Transport::Tcp, SAME_TARGET_PORT, second);
}

/// A public address outside the worker's own ranges whose answers leave
/// from it is not sent from: the answer goes back through the ingress node,
/// and the option is counted as not this worker's.
#[test]
#[ignore = "needs CAP_BPF: ./check runs it with sudo"]
fn an_option_naming_an_address_outside_the_workers_ranges_is_refused_and_counted() {
    outside_network();
    let mut bench = Bench::new();
    bench.answered_from(&[block(PUBLIC, 32)]);
    let caller = (CALLER, CALLER_PORT);
    let counted = bench.not_ours();
    assert_delivered(&bench.wrapped_naming(Transport::Tcp, caller, (OTHER_PUBLIC, GUARDED_PORT)));
    assert_eq!(
        bench.not_ours(),
        counted + 1,
        "counted as not this worker's"
    );
    assert_eq!(bench.answer_kept(&flow(Transport::Tcp, caller)), None);
    let sent = answer(Transport::Tcp, MACHINE_PORT, caller);
    assert_through_the_ingress_node(&bench.sent_by_the_machine(&sent), &sent);
}

/// Only a packet an ingress node wrapped as public may name a public port:
/// one a worker wrapped, or sent on, is delivered as before, its option
/// ignored and counted, and its answers do not leave under the address.
#[test]
#[ignore = "needs CAP_BPF: ./check runs it with sudo"]
fn an_option_on_a_packet_no_ingress_node_wrapped_as_public_is_refused_and_counted() {
    outside_network();
    let mut bench = Bench::new();
    bench.answered_from(&[block(PUBLIC, 32)]);
    for (caller, wrapping, ingress) in [
        ((CALLER, 40000), wrapped::PUBLIC, [0; 4]),
        ((CALLER, 40001), wrapped::SENT_ON, [0; 4]),
        ((CALLER, 40002), wrapped::NORMAL, [0; 4]),
    ] {
        let counted = bench.not_ours();
        let run = bench.sent_to_the_worker(
            &wrapped_call(Transport::Tcp, caller),
            OTHER_WORKER,
            wrapping,
            ingress,
            (PUBLIC, GUARDED_PORT),
        );
        assert_delivered(&run);
        assert_eq!(bench.not_ours(), counted + 1, "wrapped as {wrapping}");
        assert_eq!(bench.answer_kept(&flow(Transport::Tcp, caller)), None);
        let run = bench.sent_by_the_machine(&answer(Transport::Tcp, MACHINE_PORT, caller));
        assert_ne!(
            run.trace.ifindex, CARD,
            "not sent out under the public address"
        );
        assert_eq!(run.packet[26..30], MACHINE, "untouched");
    }
}

#[test]
#[ignore = "needs CAP_BPF: ./check runs it with sudo"]
fn what_the_machine_opens_itself_leaves_as_before() {
    outside_network();
    let mut bench = Bench::new();
    bench.answered_from(&[block(PUBLIC, 32)]);
    let caller = (CALLER, CALLER_PORT);
    bench.wrapped_naming(Transport::Tcp, caller, (PUBLIC, GUARDED_PORT));
    for sent in [
        answer(Transport::Tcp, 50000, caller),
        answer(Transport::Tcp, MACHINE_PORT, (CALLER, 40999)),
        answer(UDP, MACHINE_PORT, caller),
    ] {
        let run = bench.sent_by_the_machine(&sent);
        assert_eq!(
            run.trace.ifindex, DEVICE,
            "into the host, under the worker's address"
        );
        assert_eq!(run.packet, sent);
    }
}

/// A call that comes through the ingress node without the option again,
/// its port's answers going back through it once more, has its flow's
/// answers go that way too.
#[test]
#[ignore = "needs CAP_BPF: ./check runs it with sudo"]
fn a_call_without_the_option_has_its_answers_go_back_through_the_ingress_node_again() {
    outside_network();
    let mut bench = Bench::new();
    bench.answered_from(&[block(PUBLIC, 32)]);
    let caller = (CALLER, CALLER_PORT);
    bench.wrapped_naming(Transport::Tcp, caller, (PUBLIC, GUARDED_PORT));
    assert!(bench.answer_kept(&flow(Transport::Tcp, caller)).is_some());
    bench.wrapped_naming(Transport::Tcp, caller, ([0; 4], 0));
    assert_eq!(bench.answer_kept(&flow(Transport::Tcp, caller)), None);
    let sent = answer(Transport::Tcp, MACHINE_PORT, caller);
    assert_through_the_ingress_node(&bench.sent_by_the_machine(&sent), &sent);
}

/// An answer the worker has no route out for, or a worker whose ranges no
/// longer have answers leave from it, sends it back through the ingress
/// node, untouched.
#[test]
#[ignore = "needs CAP_BPF: ./check runs it with sudo"]
fn an_answer_with_no_way_out_of_the_worker_goes_back_through_the_ingress_node() {
    outside_network();
    let mut bench = Bench::new();
    bench.answered_from(&[block(PUBLIC, 32)]);
    let far = (UNREACHABLE, CALLER_PORT);
    bench.wrapped_naming(Transport::Tcp, far, (PUBLIC, GUARDED_PORT));
    assert!(bench.answer_kept(&flow(Transport::Tcp, far)).is_some());
    let sent = answer(Transport::Tcp, MACHINE_PORT, far);
    assert_through_the_ingress_node(&bench.sent_by_the_machine(&sent), &sent);

    let caller = (CALLER, CALLER_PORT);
    bench.wrapped_naming(Transport::Tcp, caller, (PUBLIC, GUARDED_PORT));
    bench.answered_from(&[]);
    let sent = answer(Transport::Tcp, MACHINE_PORT, caller);
    assert_through_the_ingress_node(&bench.sent_by_the_machine(&sent), &sent);
}

/// The worker's own address is never what the public port names: the
/// option is honoured only for its ranges, whatever the ingress node says.
#[test]
#[ignore = "needs CAP_BPF: ./check runs it with sudo"]
fn a_worker_with_no_ranges_whose_answers_leave_from_it_honours_no_option() {
    outside_network();
    let mut bench = Bench::new();
    let caller = (CALLER, CALLER_PORT);
    let counted = bench.not_ours();
    bench.wrapped_naming(Transport::Tcp, caller, (WORKER, GUARDED_PORT));
    assert_eq!(bench.not_ours(), counted + 1);
    assert_eq!(bench.answer_kept(&flow(Transport::Tcp, caller)), None);
    let sent = answer(Transport::Tcp, MACHINE_PORT, caller);
    assert_through_the_ingress_node(&bench.sent_by_the_machine(&sent), &sent);
}
