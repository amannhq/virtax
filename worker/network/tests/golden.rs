//! Public ports whose ranges say nothing about their answers, byte for byte
//! as the build before this one handled them: every packet below, sent
//! through the ingress node's programs and the worker's, gives the action,
//! the trace and the packet that build gave, recorded in golden/before.txt.
//!
//! The record was written by this same file run against the build before
//! (`VIRTAX_GOLDEN_WRITE=<file>`), not by the code it checks.

mod bench;

use std::fmt::Write as _;

use bench::{
    Bench, CALLER, CALLER_PORT, GUARDED_PORT, INGRESS, LOCAL_PORT, MACHINE_PORT, MOVED, OPEN_PORT,
    OTHER_CALLER, OTHER_WORKER, PUBLIC, REMOTE, Run, SAME_TARGET_PORT, STRANGER, Transport,
    UNREACHABLE, WORKER, answer, call, outside_network, packet, wrapped_call,
};
use virtax_network_maps::{hardware, wrapped};

const BEFORE: &str = include_str!("golden/before.txt");

const NONE: ([u8; 4], u16) = ([0; 4], 0);
const UDP: Transport = Transport::Udp { checksummed: true };
const BARE_UDP: Transport = Transport::Udp { checksummed: false };

fn line(name: &str, run: &Run) -> String {
    let trace = &run.trace;
    let mut hex = String::with_capacity(run.packet.len() * 2);
    for byte in &run.packet {
        write!(hex, "{byte:02x}").expect("a string takes it");
    }
    format!(
        "{name} action={} trace={},{},{:?},{},{},{:?} packet={hex}",
        run.action,
        trace.action,
        trace.ifindex,
        trace.remote,
        trace.wrapped,
        trace.reason,
        trace.ingress,
    )
}

/// Every case, in order, run on one bench: later cases depend on the flows
/// earlier ones entered.
fn cases() -> Vec<String> {
    let mut bench = Bench::new();
    let mut lines = Vec::new();
    let mut record = |name: &str, run: Run| lines.push(line(name, &run));
    let caller = (CALLER, CALLER_PORT);

    for (name, transport) in [
        ("tcp", Transport::Tcp),
        ("udp", UDP),
        ("bare-udp", BARE_UDP),
    ] {
        record(
            &format!("edge: a {name} call to a guarded port"),
            bench.at_the_edge(&call(transport, caller, (PUBLIC, GUARDED_PORT))),
        );
    }
    record(
        "edge: a call from outside the port's from",
        bench.at_the_edge(&call(
            Transport::Tcp,
            (OTHER_CALLER, CALLER_PORT),
            (PUBLIC, GUARDED_PORT),
        )),
    );
    record(
        "edge: a call to an open port",
        bench.at_the_edge(&call(Transport::Tcp, (CALLER, 40001), (PUBLIC, OPEN_PORT))),
    );
    record(
        "edge: a call to a second port to the same target",
        bench.at_the_edge(&call(
            Transport::Tcp,
            (CALLER, 40002),
            (PUBLIC, SAME_TARGET_PORT),
        )),
    );
    record(
        "edge: a call to a port to a machine on the node",
        bench.at_the_edge(&call(Transport::Tcp, caller, (PUBLIC, LOCAL_PORT))),
    );
    record(
        "edge: a call to no public port",
        bench.at_the_edge(&call(Transport::Tcp, caller, (PUBLIC, 9999))),
    );
    for (name, transport) in [
        ("tcp", Transport::Tcp),
        ("udp", UDP),
        ("bare-udp", BARE_UDP),
    ] {
        record(
            &format!("edge: the machine's {name} answer"),
            bench.back_out(
                &answer(transport, MACHINE_PORT, caller),
                WORKER,
                wrapped::PUBLIC,
            ),
        );
    }
    record(
        "edge: the answer under the second port to the same target",
        bench.back_out(
            &answer(Transport::Tcp, MACHINE_PORT, (CALLER, 40002)),
            WORKER,
            wrapped::PUBLIC,
        ),
    );
    record(
        "edge: an answer to no call",
        bench.back_out(
            &answer(Transport::Tcp, MACHINE_PORT, (CALLER, 40999)),
            WORKER,
            wrapped::PUBLIC,
        ),
    );
    record(
        "edge: an answer wrapped by no host",
        bench.back_out(
            &answer(Transport::Tcp, MACHINE_PORT, caller),
            STRANGER,
            wrapped::PUBLIC,
        ),
    );

    for (name, transport) in [
        ("tcp", Transport::Tcp),
        ("udp", UDP),
        ("bare-udp", BARE_UDP),
    ] {
        record(
            &format!("worker: a {name} call wrapped by the ingress node"),
            bench.sent_to_the_worker(
                &wrapped_call(transport, caller),
                INGRESS,
                wrapped::PUBLIC,
                [0; 4],
                NONE,
            ),
        );
        record(
            &format!("worker: the machine's {name} answer"),
            bench.sent_by_the_machine(&answer(transport, MACHINE_PORT, caller)),
        );
    }
    record(
        "worker: a call sent on naming its ingress node",
        bench.sent_to_the_worker(
            &wrapped_call(Transport::Tcp, (CALLER, 40003)),
            OTHER_WORKER,
            wrapped::SENT_ON,
            INGRESS,
            NONE,
        ),
    );
    record(
        "worker: the answer to the call sent on",
        bench.sent_by_the_machine(&answer(Transport::Tcp, MACHINE_PORT, (CALLER, 40003))),
    );
    record(
        "worker: a call wrapped by a worker",
        bench.sent_to_the_worker(
            &wrapped_call(Transport::Tcp, (CALLER, 40004)),
            OTHER_WORKER,
            wrapped::PUBLIC,
            [0; 4],
            NONE,
        ),
    );
    record(
        "worker: the answer to the call a worker wrapped",
        bench.sent_by_the_machine(&answer(Transport::Tcp, MACHINE_PORT, (CALLER, 40004))),
    );
    record(
        "worker: a public call for a machine that moved",
        bench.sent_to_the_worker(
            &packet(
                (hardware(WORKER), hardware(MOVED)),
                Transport::Tcp,
                caller,
                (MOVED, MACHINE_PORT),
                b"hello, machine",
            ),
            INGRESS,
            wrapped::PUBLIC,
            [0; 4],
            NONE,
        ),
    );
    record(
        "worker: the machine opens a connection to the outside",
        bench.sent_by_the_machine(&answer(Transport::Tcp, 50000, caller)),
    );
    record(
        "worker: the machine sends from its public port to another caller",
        bench.sent_by_the_machine(&answer(Transport::Tcp, MACHINE_PORT, (UNREACHABLE, 1))),
    );
    record(
        "worker: the machine sends to a machine on another worker",
        bench.sent_by_the_machine(&answer(Transport::Tcp, MACHINE_PORT, (REMOTE, 22))),
    );
    lines
}

#[test]
#[ignore = "needs CAP_BPF: ./check runs it with sudo"]
fn public_ports_that_say_nothing_are_handled_as_by_the_build_before() {
    outside_network();
    let now = cases();
    if let Ok(path) = std::env::var("VIRTAX_GOLDEN_WRITE") {
        std::fs::write(&path, now.join("\n") + "\n").expect("the record is written");
        return;
    }
    let before: Vec<&str> = BEFORE.lines().collect();
    assert_eq!(now.len(), before.len(), "as many cases as recorded");
    for (now, before) in now.iter().zip(before) {
        assert_eq!(now, before, "as the build before");
    }
}
