use aya_ebpf::bindings::{BPF_ANY, BPF_F_NO_PREALLOC};
use aya_ebpf::helpers::bpf_ktime_get_ns;
use aya_ebpf::macros::map;
use aya_ebpf::maps::{Array, HashMap, LruHashMap, PerCpuArray};
use virtax_network_maps::{
    Address, Config, Egress, FlowKey, Host, Left, Net, Tap, Through, Trace, flags, host, most,
    reason,
};

use crate::packet::tcp;

#[map(name = "VIRTAX_NETS")]
static NETS: HashMap<Address, Net> = HashMap::pinned(most::NETS, 0);

#[map(name = "VIRTAX_TAPS")]
static TAPS: HashMap<u32, Tap> = HashMap::pinned(most::TAPS, 0);

#[map(name = "VIRTAX_HOSTS")]
static HOSTS: HashMap<Address, Host> = HashMap::pinned(most::HOSTS, 0);

#[map(name = "VIRTAX_UNDER")]
static UNDERLAYS: HashMap<Address, Host> = HashMap::pinned(most::HOSTS, 0);

#[map(name = "VIRTAX_SERVICES")]
static SERVICES: HashMap<Address, u8> = HashMap::pinned(most::SERVICES, 0);

#[map(name = "VIRTAX_FLOWS")]
static FLOWS: LruHashMap<FlowKey, Through> = LruHashMap::pinned(most::FLOWS, 0);

#[map(name = "VIRTAX_OPENED")]
static OPENED: LruHashMap<FlowKey, u64> = LruHashMap::pinned(most::FLOWS, 0);

#[map(name = "VIRTAX_LEFT")]
static LEFT: LruHashMap<FlowKey, Left> = LruHashMap::pinned(most::LEFT, 0);

#[map(name = "VIRTAX_EGRESS")]
static EGRESS: HashMap<Address, Egress> = HashMap::pinned(most::NETS, BPF_F_NO_PREALLOC);

#[map(name = "VIRTAX_SEEN")]
static SEEN: HashMap<Address, u64> = HashMap::pinned(most::NETS, 0);

#[map(name = "VIRTAX_CONFIG")]
static CONFIG: Array<Config> = Array::pinned(1, 0);

#[map(name = "VIRTAX_TRACE")]
static TRACE: Array<Trace> = Array::pinned(1, 0);

/// The packets the programs dropped, by reason, for the node to say: kept
/// whether or not tracing is on.
#[map(name = "VIRTAX_DROPS")]
static DROPS: PerCpuArray<u64> = PerCpuArray::with_max_entries(reason::MOST, 0);

/// Room for a Geneve option off the stack, which the programs that wrap
/// have little of.
#[map(name = "VIRTAX_OPTION")]
static OPTION: PerCpuArray<crate::wrap::IngressOption> = PerCpuArray::with_max_entries(1, 0);

pub fn option() -> Option<*mut crate::wrap::IngressOption> {
    OPTION.get_ptr_mut(0)
}

pub fn config() -> Option<&'static Config> {
    CONFIG.get(0)
}

pub fn net(address: Address) -> Option<Net> {
    // SAFETY: the value is copied out at once; a concurrent update can only make it a mix of two entries the worker wrote.
    unsafe { NETS.get(&address).copied() }
}

pub fn tap(ifindex: u32) -> Option<Tap> {
    // SAFETY: as in net.
    unsafe { TAPS.get(&ifindex).copied() }
}

pub fn host(address: Address) -> Option<Host> {
    // SAFETY: as in net.
    unsafe { HOSTS.get(&address).copied() }
}

pub fn is_underlay(address: Address) -> bool {
    UNDERLAYS.get_ptr(&address).is_some()
}

/// Whether `address` is the underlay of a host of kind `kind`.
pub fn underlay_is(address: Address, kind: u8) -> bool {
    // SAFETY: as in net.
    unsafe {
        UNDERLAYS
            .get(&address)
            .is_some_and(|found| found.kind == kind)
    }
}

pub fn is_this_host(address: Address) -> bool {
    SERVICES.get_ptr(&address).is_some()
        || host(address).is_some_and(|host| host.kind == host::THIS)
}

pub fn entered(key: &FlowKey, through: Address) {
    let known = match FLOWS.get_ptr(key) {
        // SAFETY: the pointer is the map's value for this key, valid for the program's run.
        Some(at) => unsafe { (*at).ingress == through },
        None => false,
    };
    if !known {
        let _ = FLOWS.insert(key, &Through { ingress: through }, u64::from(BPF_ANY));
    }
}

pub fn through(key: &FlowKey) -> Option<Address> {
    // SAFETY: as in net.
    unsafe { FLOWS.get(key).map(|through| through.ingress) }
}

pub fn opened(key: &FlowKey) {
    // SAFETY: bpf_ktime_get_ns has no preconditions.
    let now = unsafe { bpf_ktime_get_ns() };
    match OPENED.get_ptr_mut(key) {
        // SAFETY: the pointer is the map's value for this key, valid for the program's run; an 8-byte store cannot tear.
        Some(at) => unsafe { at.write_volatile(now) },
        None => {
            let _ = OPENED.insert(key, &now, u64::from(BPF_ANY));
        }
    }
}

pub fn left_behind(key: &FlowKey, flags: u8) -> Option<Address> {
    const CLOSING: u64 = 120_000_000_000;
    let at = LEFT.get_ptr_mut(key)?;
    // SAFETY: bpf_ktime_get_ns has no preconditions.
    let now = unsafe { bpf_ktime_get_ns() };
    // SAFETY: the pointer is the map's value for this key, valid for the program's run.
    let (worker, until) = unsafe { ((*at).worker, (*at).until) };
    if now >= until {
        let _ = LEFT.remove(key);
        return None;
    }
    if flags & tcp::RST != 0 {
        let _ = LEFT.remove(key);
    } else if flags & tcp::FIN != 0 && until > now + CLOSING {
        // SAFETY: as above; an 8-byte store cannot tear.
        unsafe { (&raw mut (*at).until).write_volatile(now + CLOSING) };
    }
    Some(worker)
}

pub fn egress(address: Address) -> Option<&'static Egress> {
    // SAFETY: the entry is read where it lies, since it is larger than the stack; the worker replaces entries whole.
    unsafe { EGRESS.get(&address) }
}

pub fn seen(address: Address) {
    // SAFETY: bpf_ktime_get_ns has no preconditions.
    let now = unsafe { bpf_ktime_get_ns() };
    match SEEN.get_ptr_mut(&address) {
        // SAFETY: the pointer is the map's value for this key, valid for the program's run; an 8-byte store cannot tear.
        Some(at) => unsafe { at.write_volatile(now) },
        None => {
            let _ = SEEN.insert(&address, &now, u64::from(BPF_ANY));
        }
    }
}

/// Counts a packet the program dropped under `slot`: its reason, or the
/// program's own slot where the decision's reason is not at hand (counting by
/// reason inside the decisions changes the code the verifier is given for the
/// machine's program).
pub fn dropped(slot: u32) {
    if let Some(count) = DROPS.get_ptr_mut(slot) {
        // SAFETY: the pointer is this processor's count for the slot, valid for the program's run.
        unsafe { *count += 1 };
    }
}

pub fn trace(config: &Config, trace: Trace) {
    if config.flags & flags::TRACE == 0 {
        return;
    }
    if let Some(at) = TRACE.get_ptr_mut(0) {
        // SAFETY: the pointer is the array's only value, valid for the program's run.
        unsafe { at.write(trace) };
    }
}
