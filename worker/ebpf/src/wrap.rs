use core::mem::offset_of;

use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::{__sk_buff, BPF_F_ZERO_CSUM_TX, bpf_tunnel_key};
use aya_ebpf::helpers::{
    bpf_skb_get_tunnel_key, bpf_skb_get_tunnel_opt, bpf_skb_set_tunnel_key, bpf_skb_set_tunnel_opt,
};
use aya_ebpf::programs::TcContext;
use virtax_network_maps::{Address, Back, Config, flags, option};

use crate::maps;

const TTL: u8 = 64;
const KEY: u32 = offset_of!(bpf_tunnel_key, __bindgen_anon_3) as u32;
const WHOLE_KEY: u32 = size_of::<bpf_tunnel_key>() as u32;

/// No ingress node: the packet did not come through a public port.
pub const NO_INGRESS: Address = [0; 4];

/// A Geneve option as it is on the wire: its class, its type (the top bit,
/// critical, clear), its length in four-byte words, then an address: the
/// ingress node in the ingress option, which ends there; the public port's
/// address in the public option, followed by its port.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Room {
    class: [u8; 2],
    kind: u8,
    words: u8,
    address: Address,
    port: [u8; 2],
    _pad: [u8; 2],
}

/// The ingress option's length, its header and the ingress node.
const OPTION: u32 = 8;

/// The public option's length, the ingress option's and the port.
const PUBLIC_OPTION: u32 = option::PUBLIC_BYTES as u32;
const _: () = assert!(size_of::<Room>() == option::PUBLIC_BYTES as usize);

/// The bytes the option adds to a wrapped packet.
pub const OPTION_BYTES: u16 = OPTION as u16;

/// No public port: the packet's answers go back through the ingress node.
pub const NO_PUBLIC: Back = Back {
    address: [0; 4],
    port: [0; 2],
    _pad: [0; 2],
};

pub struct Wrapping {
    pub source: Address,
    pub wrapped: u32,
    /// The ingress node the worker that wrapped it says it came through.
    pub ingress: Address,
    /// The public port the ingress node that wrapped it says its answers
    /// leave under, from this worker.
    pub public: Back,
}

pub fn wrap(
    ctx: &TcContext,
    config: &Config,
    remote: Address,
    wrapped: u32,
    ingress: Address,
) -> Result<(), ()> {
    // SAFETY: bpf_tunnel_key is plain integers, for which zero is a valid value.
    let mut key: bpf_tunnel_key = unsafe { core::mem::zeroed() };
    key.tunnel_id = wrapped;
    key.__bindgen_anon_1.remote_ipv4 = u32::from_be_bytes(remote);
    key.tunnel_ttl = TTL;
    key.__bindgen_anon_3.local_ipv4 = u32::from_be_bytes(config.underlay);
    // SAFETY: the context is the program's own skb, and the key is a live stack value of the size given.
    let set = unsafe {
        bpf_skb_set_tunnel_key(
            ctx.as_ptr().cast::<__sk_buff>(),
            &raw mut key,
            WHOLE_KEY,
            u64::from(BPF_F_ZERO_CSUM_TX),
        )
    };
    if set < 0 {
        return Err(());
    }
    if ingress == NO_INGRESS {
        return Ok(());
    }
    let room = maps::option().ok_or(())?;
    // SAFETY: the pointer is this CPU's slot of the option map, valid for the program's run and used by nothing else meanwhile.
    let set = unsafe {
        *room = Room {
            class: option::CLASS.to_be_bytes(),
            kind: option::INGRESS,
            words: option::WORDS,
            address: ingress,
            port: [0; 2],
            _pad: [0; 2],
        };
        bpf_skb_set_tunnel_opt(ctx.as_ptr().cast::<__sk_buff>(), room.cast(), OPTION)
    };
    if set < 0 { Err(()) } else { Ok(()) }
}

pub fn unwrapped(ctx: &TcContext, config: &Config, traced: [u32; 5]) -> Option<Wrapping> {
    if config.flags & flags::TRACE != 0 {
        return Some(Wrapping {
            source: traced[0].to_be_bytes(),
            wrapped: traced[1],
            ingress: traced[2].to_be_bytes(),
            public: Back {
                address: traced[3].to_be_bytes(),
                port: (traced[4] as u16).to_be_bytes(),
                _pad: [0; 2],
            },
        });
    }
    // SAFETY: bpf_tunnel_key is plain integers, for which zero is a valid value.
    let mut key: bpf_tunnel_key = unsafe { core::mem::zeroed() };
    // SAFETY: the context is the program's own skb, and the key is a live stack value of the size given.
    let got =
        unsafe { bpf_skb_get_tunnel_key(ctx.as_ptr().cast::<__sk_buff>(), &raw mut key, KEY, 0) };
    if got < 0 {
        return None;
    }
    // SAFETY: the helper fills remote_ipv4 for a tunnel over IPv4, the only kind virtax makes.
    let remote = unsafe { key.__bindgen_anon_1.remote_ipv4 };
    let mut wrapping = Wrapping {
        source: remote.to_be_bytes(),
        wrapped: key.tunnel_id,
        ingress: NO_INGRESS,
        public: NO_PUBLIC,
    };
    options(ctx, &mut wrapping);
    Some(wrapping)
}

/// What the packet's Geneve option says, when it carries one option this
/// program knows and nothing else: the ingress node it came through, or the
/// public port its answers leave under.
fn options(ctx: &TcContext, wrapping: &mut Wrapping) {
    let Some(room) = maps::option() else {
        return;
    };
    // SAFETY: the pointer is this CPU's slot of the option map, of the size given, valid for the program's run.
    let got = unsafe {
        bpf_skb_get_tunnel_opt(ctx.as_ptr().cast::<__sk_buff>(), room.cast(), PUBLIC_OPTION)
    };
    // SAFETY: as above; the helper wrote the options into it.
    let found = unsafe { *room };
    if found.class != option::CLASS.to_be_bytes() {
        return;
    }
    let words = found.words & 0x1f;
    if got == i64::from(OPTION) && found.kind == option::INGRESS && words == option::WORDS {
        wrapping.ingress = found.address;
    } else if got == i64::from(PUBLIC_OPTION)
        && found.kind == option::PUBLIC
        && words == option::PUBLIC_WORDS
    {
        wrapping.public = Back {
            address: found.address,
            port: found.port,
            _pad: [0; 2],
        };
    }
}
