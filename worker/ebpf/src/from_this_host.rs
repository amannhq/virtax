use aya_ebpf::programs::TcContext;
use virtax_network_maps::{Config, wrapped};

use crate::decision::{Decision, Reason};
use crate::packet::{End, Frame, IPV4, same};
use crate::{deliver, maps, nodes};

pub fn from_this_host(ctx: &TcContext, config: &Config) -> i32 {
    decide(ctx, config).conclude(ctx, config)
}

fn decide(ctx: &TcContext, config: &Config) -> Decision {
    let Some(frame) = Frame::headers(ctx) else {
        return Decision::Drop(Reason::Short);
    };
    let Some(ethernet) = frame.ethernet() else {
        return Decision::Drop(Reason::Short);
    };
    if !same(&ethernet.kind, &IPV4) {
        return Decision::Drop(Reason::NotIpv4);
    }
    let Some(packet) = frame.ipv4() else {
        return Decision::Drop(Reason::Short);
    };
    let destination = packet.ip.destination;
    if nodes::host_opens(&packet)
        && let Some(flow) = packet.flow(End::Destination)
    {
        maps::node_opened(&flow);
    }
    match maps::net(destination) {
        Some(net) => deliver::to_net(frame, config, &net, destination, wrapped::NORMAL),
        None => Decision::Drop(Reason::NoRoute),
    }
}
