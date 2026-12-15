use aya_ebpf::bindings::TC_ACT_REDIRECT;
use aya_ebpf::programs::TcContext;
use virtax_network_maps::{Config, Scoped, Trace, hardware, host, reason, scope, wrapped};

use crate::decision::{Decision, Reason};
use crate::packet::{ARP, Frame, IPV4, Packet, same};
use crate::{arp, deliver, dhcp, machine, maps, nodes};

/// What a machine sends through the net of a connected network that `tap`
/// is: its questions of where an address is and for its settings answered
/// as on any net, and the rest sent within its own network, to the gateway
/// for names, and nowhere else of the cluster's.
pub fn at_the_machine(mut ctx: TcContext, config: &Config, ifindex: u32, tap: Scoped) -> i32 {
    let Some(frame) = Frame::headers(&ctx) else {
        return Decision::Drop(Reason::Short).conclude(&ctx, config);
    };
    let Some(ethernet) = frame.ethernet() else {
        return Decision::Drop(Reason::Short).conclude(&ctx, config);
    };
    let decision = if same(&ethernet.kind, &ARP) {
        arp::answer(frame, config, tap.address, ifindex)
    } else if !same(&ethernet.kind, &IPV4) {
        Decision::Drop(Reason::NotIpv4)
    } else if let Some(packet) = frame.ipv4() {
        if machine::asks_settings(&packet) {
            let action = dhcp::answer(&mut ctx, config, ifindex, tap.address);
            maps::trace(
                config,
                Trace {
                    action: action as u32,
                    ifindex: if action == TC_ACT_REDIRECT {
                        ifindex
                    } else {
                        0
                    },
                    reason: reason::DHCP,
                    ..Trace::default()
                },
            );
            return action;
        }
        route(frame, config, tap)
    } else {
        Decision::Drop(Reason::Short)
    };
    decision.conclude(&ctx, config)
}

// More arguments than a BPF call passes in registers: inlined it takes none.
#[inline(always)]
fn route(frame: Frame, config: &Config, tap: Scoped) -> Decision {
    let (Some(ethernet), Some(packet)) = (frame.ethernet(), frame.ipv4()) else {
        return Decision::Drop(Reason::Short);
    };
    let source = packet.ip.source;
    if !same(&source, &tap.address) || !same(&ethernet.source, &hardware(tap.address)) {
        return Decision::Drop(Reason::Spoofed);
    }
    let destination = packet.ip.destination;
    if nodes::reaches_many(destination, config) {
        return Decision::Drop(Reason::Node);
    }
    maps::seen_in(tap.vni, source);
    if same(&destination, &config.gateway) {
        return Decision::Drop(Reason::Node);
    }
    let Some(net) = maps::scoped_net(Scoped {
        vni: tap.vni,
        address: destination,
    }) else {
        return Decision::Drop(Reason::NoRoute);
    };
    let one_network = maps::scoped_net(tap).is_some_and(|sender| sender.network == net.network);
    if !one_network {
        return Decision::Drop(Reason::OtherNetwork);
    }
    deliver::to_net(frame, config, &net, tap.vni, destination, wrapped::NORMAL)
}

/// What another worker wrapped for a net of the connected scope `vni`: given
/// to its machine when it is here and the sender is a net of the same
/// network, sent on once when it moved, and dropped otherwise. Nothing of it
/// reaches a net of another scope or the host.
// More arguments than a BPF call passes in registers: inlined it takes none.
#[inline(always)]
pub fn from_other_hosts(
    frame: Frame,
    packet: &Packet,
    config: &Config,
    vni: u32,
    wrapper: [u8; 4],
    kind: u32,
) -> Decision {
    if vni == scope::CLUSTER || !maps::underlay_is(wrapper, host::WORKER) {
        return Decision::Drop(Reason::UnknownSource);
    }
    let destination = packet.ip.destination;
    let Some(net) = maps::scoped_net(Scoped {
        vni,
        address: destination,
    }) else {
        return Decision::Drop(Reason::NoRoute);
    };
    let Some(sender) = maps::scoped_net(Scoped {
        vni,
        address: packet.ip.source,
    }) else {
        return Decision::Drop(Reason::UnknownSource);
    };
    if sender.network != net.network {
        return Decision::Drop(Reason::OtherNetwork);
    }
    if kind == wrapped::SCOPED && deliver::there(&sender) != Some(wrapper) {
        return Decision::Drop(Reason::UnknownSource);
    }
    match (deliver::here(&net), kind) {
        (Some(_), _) => deliver::to_net(frame, config, &net, vni, destination, wrapped::NORMAL),
        (None, wrapped::SCOPED_SENT_ON) => Decision::Drop(Reason::SentOnTwice),
        (None, _) => deliver::to_net(frame, config, &net, vni, destination, wrapped::SENT_ON),
    }
}
