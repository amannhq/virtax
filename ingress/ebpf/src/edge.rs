use aya_ebpf::programs::TcContext;
use virtax_network_maps::{Address, Config, MOST_BLOCKS, Net, Public, hardware, place, wrapped};

use crate::decision::{Outcome, Reason};
use crate::flow::{End, Flow, Point, back, flow_key, readdress};
use crate::{maps, wrap};

enum Place {
    Here { ifindex: u32 },
    There { worker: Address },
}

impl Place {
    fn of(net: &Net) -> Option<Self> {
        match net.kind {
            place::HERE => Some(Self::Here { ifindex: net.place }),
            place::THERE => Some(Self::There {
                worker: net.place.to_ne_bytes(),
            }),
            _ => None,
        }
    }
}

pub fn at_the_edge(ctx: &TcContext, config: &Config) -> i32 {
    decide(ctx, config).conclude(config)
}

fn decide(ctx: &TcContext, config: &Config) -> Outcome {
    let Some(flow) = Flow::read(ctx) else {
        return Outcome::pass();
    };
    let port = flow.key(End::Destination);
    let Some(public) = maps::public(&port) else {
        return Outcome::pass();
    };
    if !allowed(public, flow.source.address) {
        return Outcome::drop(Reason::Blocked);
    }
    let machine = Point {
        address: public.address,
        port: public.port,
    };
    let Some(place) = maps::net(machine.address).as_ref().and_then(Place::of) else {
        return Outcome::drop(Reason::NoRoute);
    };
    if let Some(cap) = maps::segment(&port)
        && flow.cap_segment(ctx, cap).is_err()
    {
        return Outcome::drop(Reason::Rewriting);
    }
    if flow.rewrite(ctx, End::Destination, machine).is_err() {
        return Outcome::drop(Reason::Rewriting);
    }
    let source = match place {
        Place::Here { .. } => config.gateway,
        Place::There { .. } => config.this,
    };
    if readdress(ctx, hardware(machine.address), hardware(source)).is_err() {
        return Outcome::drop(Reason::Rewriting);
    }
    let entered = flow_key(machine, flow.source, flow.transport);
    maps::entered(&entered, back(flow.destination));
    match place {
        Place::Here { ifindex } => {
            maps::through(&entered, config.underlay);
            maps::seen(machine.address);
            Outcome::redirect(ifindex, machine.address)
        }
        Place::There { worker } => {
            let answers = (maps::from_worker(&port) && wrap::fits(flow.length, config))
                .then(|| back(flow.destination));
            Outcome::wrap(ctx, config, worker, wrapped::PUBLIC, answers)
        }
    }
}

fn allowed(public: &Public, source: Address) -> bool {
    if public.everyone != 0 {
        return true;
    }
    let source = u32::from_ne_bytes(source);
    let count = usize::from(public.count);
    let mut at = 0;
    while at < MOST_BLOCKS && at < count {
        let block = &public.from[at];
        let mask = u32::from_ne_bytes(block.mask);
        if (source ^ u32::from_ne_bytes(block.address)) & mask == 0 {
            return true;
        }
        at += 1;
    }
    false
}
