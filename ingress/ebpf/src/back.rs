use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::__sk_buff;
use aya_ebpf::programs::TcContext;
use virtax_network_maps::{Config, wrapped};

use crate::decision::{Outcome, Reason};
use crate::flow::{End, Flow, Point, flow_key, readdress};
use crate::route::{self, Route};
use crate::{maps, wrap};

pub fn back_out(ctx: &TcContext, config: &Config) -> i32 {
    decide(ctx, config).conclude(config)
}

fn decide(ctx: &TcContext, config: &Config) -> Outcome {
    let Some(flow) = Flow::read(ctx) else {
        return Outcome::next();
    };
    let Some(wrapping) = wrap::wrapper(ctx, config) else {
        return Outcome::next();
    };
    if wrapping.wrapped != wrapped::PUBLIC {
        return Outcome::next();
    }
    if !maps::is_underlay(wrapping.source) {
        return Outcome::drop(Reason::UnknownSource);
    }
    let Some(back) = maps::back(&flow_key(flow.source, flow.destination, flow.transport)) else {
        return Outcome::drop(Reason::NoRoute);
    };
    let public = Point {
        address: back.address,
        port: back.port,
    };
    let still = maps::public(&Flow::key_of(public, flow.transport))
        .is_some_and(|port| port.address == flow.source.address && port.port == flow.source.port);
    if !still {
        return Outcome::drop(Reason::NoRoute);
    }
    let Some(route) = route::out(ctx, arrived(ctx), &flow, public) else {
        return Outcome::drop(Reason::NoRoute);
    };
    if flow.rewrite(ctx, End::Source, public).is_err() {
        return Outcome::drop(Reason::Rewriting);
    }
    match route {
        Route::Neighbour {
            ifindex,
            next_hop,
            source,
            destination,
        } => match readdress(ctx, destination, source) {
            Ok(()) => Outcome::redirect(ifindex, next_hop),
            Err(()) => Outcome::drop(Reason::Rewriting),
        },
        Route::Unresolved { ifindex } => Outcome::resolve(ifindex),
    }
}

fn arrived(ctx: &TcContext) -> u32 {
    let skb = ctx.as_ptr().cast::<__sk_buff>();
    // SAFETY: the context is the program's own skb, whose ifindex a classifier may read.
    unsafe { (*skb).ifindex }
}
