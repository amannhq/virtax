use core::mem::offset_of;

use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::{__sk_buff, BPF_F_ZERO_CSUM_TX, bpf_tunnel_key};
use aya_ebpf::helpers::{bpf_skb_get_tunnel_key, bpf_skb_set_tunnel_key, bpf_skb_set_tunnel_opt};
use aya_ebpf::programs::TcContext;
use virtax_network_maps::{Address, Back, Config, flags, option};

use crate::maps;

/// The public option as it is on the wire: its class, its type (the top bit,
/// critical, clear), its length in four-byte words, and the public port's
/// address and port.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PublicOption {
    class: [u8; 2],
    kind: u8,
    words: u8,
    address: Address,
    port: [u8; 2],
    _pad: [u8; 2],
}

const OPTION: u32 = option::PUBLIC_BYTES as u32;
const _: () = assert!(size_of::<PublicOption>() == option::PUBLIC_BYTES as usize);

/// Whether an IP packet of `length` bytes still fits the underlay wrapped
/// with the public option: the worker keeps what it learned for a flow, so a
/// packet too big for it goes without, whole.
pub fn fits(length: u16, config: &Config) -> bool {
    option::public_fits(length, config.mtu)
}

const TTL: u8 = 64;
const KEY: u32 = offset_of!(bpf_tunnel_key, __bindgen_anon_3) as u32;
const WHOLE_KEY: u32 = size_of::<bpf_tunnel_key>() as u32;

/// Wraps the packet to `remote`; with `public`, adds the public option that
/// has the worker send the answers out under that address and port.
pub fn wrap(
    ctx: &TcContext,
    config: &Config,
    remote: Address,
    wrapped: u32,
    public: Option<Back>,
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
    let Some(public) = public else {
        return Ok(());
    };
    let room = maps::option().ok_or(())?;
    // SAFETY: the pointer is this CPU's slot of the option map, valid for the program's run and used by nothing else meanwhile.
    let set = unsafe {
        *room = PublicOption {
            class: option::CLASS.to_be_bytes(),
            kind: option::PUBLIC,
            words: option::PUBLIC_WORDS,
            address: public.address,
            port: public.port,
            _pad: [0; 2],
        };
        bpf_skb_set_tunnel_opt(ctx.as_ptr().cast::<__sk_buff>(), room.cast(), OPTION)
    };
    if set < 0 { Err(()) } else { Ok(()) }
}

pub struct Wrapping {
    pub source: Address,
    pub wrapped: u32,
}

pub fn wrapper(ctx: &TcContext, config: &Config) -> Option<Wrapping> {
    if config.flags & flags::TRACE != 0 {
        let skb = ctx.as_ptr().cast::<__sk_buff>();
        // SAFETY: the context is the program's own skb, whose cb a classifier may read.
        let traced = unsafe { [(*skb).cb[0], (*skb).cb[1]] };
        return Some(Wrapping {
            source: traced[0].to_be_bytes(),
            wrapped: traced[1],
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
    Some(Wrapping {
        source: remote.to_be_bytes(),
        wrapped: key.tunnel_id,
    })
}
