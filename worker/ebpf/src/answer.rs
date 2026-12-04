use aya_ebpf::EbpfContext;
use aya_ebpf::bindings::{BPF_F_MARK_MANGLED_0, BPF_F_PSEUDO_HDR, BPF_FIB_LKUP_RET_SUCCESS};
use aya_ebpf::helpers::bpf_fib_lookup as fib_lookup;
use aya_ebpf::programs::TcContext;
use virtax_network_maps::{Address, Back, Config, Hardware, protocol};

use crate::maps;

const AF_INET: u8 = 2;
const ETHERNET: usize = 14;
const IP_CHECKSUM: usize = ETHERNET + 10;
const IP_SOURCE: usize = ETHERNET + 12;
const FRAGMENT_OFFSET: u16 = 0x1fff;
const TCP_CHECKSUM: usize = 16;
const UDP_CHECKSUM: usize = 6;
const ADDRESS_SIZE: u64 = 4;
const PORT_SIZE: u64 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
struct Ipv4 {
    version_length: u8,
    service: u8,
    length: [u8; 2],
    identification: [u8; 2],
    fragment: [u8; 2],
    ttl: u8,
    protocol: u8,
    checksum: [u8; 2],
    source: Address,
    destination: Address,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Ports {
    source: [u8; 2],
    destination: [u8; 2],
}

/// Why a machine's answer did not leave from this worker: whether it can
/// still go back through the ingress node it came through, untouched.
pub enum NotSent {
    Untouched,
    Spoilt,
}

/// Has a machine's answer leave by this worker's card under the public
/// port's address and port `public`, as an ingress node would send it, and
/// says the card to redirect it to. A route whose next hop the host has not
/// resolved leaves the answer untouched, to go through the ingress node.
pub fn send(ctx: &TcContext, config: &Config, public: Back) -> Result<u32, NotSent> {
    let ip: Ipv4 = ctx.load(ETHERNET).map_err(|_| NotSent::Untouched)?;
    let header = usize::from(ip.version_length & 0x0f) * 4;
    if ip.version_length >> 4 != 4
        || header < size_of::<Ipv4>()
        || u16::from_be_bytes(ip.fragment) & FRAGMENT_OFFSET != 0
    {
        return Err(NotSent::Untouched);
    }
    let (checksum, mangled) = match ip.protocol {
        protocol::TCP => (TCP_CHECKSUM, 0),
        protocol::UDP => (UDP_CHECKSUM, u64::from(BPF_F_MARK_MANGLED_0)),
        _ => return Err(NotSent::Untouched),
    };
    let start = ETHERNET + header;
    let ports: Ports = ctx.load(start).map_err(|_| NotSent::Untouched)?;
    let route = out(ctx, config, &ip, ports.destination, public).ok_or(NotSent::Untouched)?;
    let old = u64::from(u32::from_ne_bytes(ip.source));
    let new = u64::from(u32::from_ne_bytes(public.address));
    let spoilt = |_| NotSent::Spoilt;
    ctx.l3_csum_replace(IP_CHECKSUM, old, new, ADDRESS_SIZE)
        .map_err(spoilt)?;
    ctx.l4_csum_replace(
        start + checksum,
        old,
        new,
        u64::from(BPF_F_PSEUDO_HDR) | mangled | ADDRESS_SIZE,
    )
    .map_err(spoilt)?;
    ctx.l4_csum_replace(
        start + checksum,
        u64::from(u16::from_ne_bytes(ports.source)),
        u64::from(u16::from_ne_bytes(public.port)),
        mangled | PORT_SIZE,
    )
    .map_err(spoilt)?;
    ctx.store(IP_SOURCE, &public.address, 0).map_err(spoilt)?;
    ctx.store(start, &public.port, 0).map_err(spoilt)?;
    ctx.store(0, &route.destination, 0).map_err(spoilt)?;
    ctx.store(6, &route.source, 0).map_err(spoilt)?;
    Ok(route.ifindex)
}

struct Route {
    ifindex: u32,
    source: Hardware,
    destination: Hardware,
}

/// The route out for the answer as it will leave, under `public`, looked up
/// as the host would route what the machine sends: from the device the
/// machines' traffic enters the host by. No length is given, as at the
/// ingress node's edge: the kernel checks each segment against the card.
fn out(ctx: &TcContext, config: &Config, ip: &Ipv4, port: [u8; 2], public: Back) -> Option<Route> {
    let params = maps::fib()?;
    // SAFETY: the pointer is this CPU's slot of the lookup map, valid for the program's run and used by nothing else meanwhile; bpf_fib_lookup is plain integers, for which zero is a valid value.
    let found = unsafe {
        *params = core::mem::zeroed();
        (*params).family = AF_INET;
        (*params).l4_protocol = ip.protocol;
        (*params).sport = u16::from_ne_bytes(public.port);
        (*params).dport = u16::from_ne_bytes(port);
        (*params).ifindex = config.device;
        (*params).__bindgen_anon_2.tos = ip.service;
        (*params).__bindgen_anon_3.ipv4_src = u32::from_ne_bytes(public.address);
        (*params).__bindgen_anon_4.ipv4_dst = u32::from_ne_bytes(ip.destination);
        fib_lookup(
            ctx.as_ptr(),
            params,
            size_of::<aya_ebpf::bindings::bpf_fib_lookup>() as i32,
            0,
        )
    };
    if u32::try_from(found) != Ok(BPF_FIB_LKUP_RET_SUCCESS) {
        return None;
    }
    // SAFETY: as above; a successful lookup fills the card's index and both hardware addresses.
    let (ifindex, hardware) = unsafe {
        (
            (*params).ifindex,
            (*params).__bindgen_anon_6.__bindgen_anon_2,
        )
    };
    Some(Route {
        ifindex,
        source: hardware.smac,
        destination: hardware.dmac,
    })
}
