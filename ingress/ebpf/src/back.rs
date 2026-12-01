use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::__sk_buff;
use aya_ebpf::programs::TcContext;
use virtax_network_maps::Config;

use crate::decision::{Outcome, Reason};
use crate::flow::{End, Flow, Point, readdress};
use crate::route::{self, Route};
use crate::{maps, wrap};

pub fn back_out(ctx: &TcContext, config: &Config) -> i32 {
    decide(ctx, config).conclude(config)
}

fn decide(ctx: &TcContext, config: &Config) -> Outcome {
    let Some(flow) = Flow::read(ctx) else {
        return Outcome::next();
    };
    let Some(back) = maps::back(&flow.key(End::Source)) else {
        return Outcome::next();
    };
    let Some(wrapper) = wrap::wrapper(ctx, config) else {
        return Outcome::drop(Reason::NotWrapped);
    };
    if !maps::is_underlay(wrapper) {
        return Outcome::drop(Reason::UnknownSource);
    }
    let public = Point {
        address: back.address,
        port: back.port,
    };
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
