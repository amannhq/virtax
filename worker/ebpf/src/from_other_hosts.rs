use aya_ebpf::programs::TcContext;
use virtax_network_maps::{Address, Config, place, wrapped};

use crate::decision::{Decision, Reason};
use crate::egress::{self, Leaving};
use crate::packet::{self, End, Frame, IPV4, Packet, same};
use crate::wrap;
use crate::{deliver, maps};

pub fn from_other_hosts(ctx: &TcContext, config: &Config) -> i32 {
    let traced = packet::fields(ctx).traced;
    decide(ctx, config, traced).conclude(ctx, config)
}

fn decide(ctx: &TcContext, config: &Config, traced: [u32; 2]) -> Decision {
    let Some(wrapping) = wrap::unwrapped(ctx, config, traced) else {
        return Decision::Drop(Reason::NotWrapped);
    };
    if !maps::is_underlay(wrapping.source) {
        return Decision::Drop(Reason::UnknownSource);
    }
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
    if wrapping.wrapped == wrapped::LEFT {
        return left_here(frame, &packet, config, wrapping.source);
    }
    let Some(net) = maps::net(destination) else {
        return if maps::is_this_host(destination) {
            deliver::to_the_host(frame, config)
        } else {
            Decision::Drop(Reason::NoRoute)
        };
    };
    let here = deliver::here(&net).is_some();
    if here
        && wrapping.wrapped == wrapped::PUBLIC
        && let Some(flow) = packet.flow(End::Destination)
    {
        maps::entered(&flow, wrapping.source);
    }
    if !here {
        return if wrapping.wrapped == wrapped::SENT_ON {
            Decision::Drop(Reason::SentOnTwice)
        } else {
            deliver::to_net(frame, config, &net, destination, wrapped::SENT_ON)
        };
    }
    match maps::net(packet.ip.source) {
        Some(sender) if sender.network != net.network => Decision::Drop(Reason::OtherNetwork),
        _ => deliver::to_net(frame, config, &net, destination, wrapped::NORMAL),
    }
}

fn left_here(frame: Frame, packet: &Packet, config: &Config, wrapper: Address) -> Decision {
    let source = packet.ip.source;
    let destination = packet.ip.destination;
    let moved_there = maps::net(source)
        .is_some_and(|net| net.kind == place::THERE && net.place == u32::from_ne_bytes(wrapper));
    let outside = maps::net(destination).is_none()
        && maps::host(destination).is_none()
        && !maps::is_this_host(destination);
    if !moved_there || !outside {
        return Decision::Drop(Reason::NotLeftHere);
    }
    let leaving = Leaving::of(packet);

    if !egress::allows(maps::egress(source), &leaving) {
        return Decision::Drop(Reason::Egress);
    }
    deliver::to_the_host(frame, config)
}
