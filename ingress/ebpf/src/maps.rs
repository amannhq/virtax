use aya_ebpf::bindings::BPF_ANY;
use aya_ebpf::helpers::bpf_ktime_get_ns;
use aya_ebpf::macros::map;
use aya_ebpf::maps::{Array, HashMap};
use virtax_network_maps::{Address, Back, Config, Host, Net, PortKey, Public, Trace, flags, most};

#[map(name = "VIRTAX_NETS")]
static NETS: HashMap<Address, Net> = HashMap::pinned(most::NETS, 0);

#[map(name = "VIRTAX_UNDER")]
static UNDERLAYS: HashMap<Address, Host> = HashMap::pinned(most::HOSTS, 0);

#[map(name = "VIRTAX_PUBLIC")]
static PUBLIC: HashMap<PortKey, Public> = HashMap::pinned(most::PORTS, 0);

#[map(name = "VIRTAX_BACK")]
static BACK: HashMap<PortKey, Back> = HashMap::pinned(most::PORTS, 0);

#[map(name = "VIRTAX_SEEN")]
static SEEN: HashMap<Address, u64> = HashMap::pinned(most::NETS, 0);

#[map(name = "VIRTAX_CONFIG")]
static CONFIG: Array<Config> = Array::pinned(1, 0);

#[map(name = "VIRTAX_TRACE")]
static TRACE: Array<Trace> = Array::pinned(1, 0);

pub fn config() -> Option<&'static Config> {
    CONFIG.get(0)
}

pub fn net(address: Address) -> Option<Net> {
    // SAFETY: the value is copied out at once; a concurrent update can only make it a mix of two entries the worker wrote.
    unsafe { NETS.get(&address).copied() }
}

pub fn is_underlay(address: Address) -> bool {
    UNDERLAYS.get_ptr(&address).is_some()
}

pub fn public(key: &PortKey) -> Option<&'static Public> {
    // SAFETY: the entry is read where it lies, since its blocks make it large; the ingress node replaces entries whole.
    unsafe { PUBLIC.get(key) }
}

pub fn back(key: &PortKey) -> Option<Back> {
    // SAFETY: as in net.
    unsafe { BACK.get(key).copied() }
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

pub fn trace(config: &Config, trace: Trace) {
    if config.flags & flags::TRACE == 0 {
        return;
    }
    if let Some(at) = TRACE.get_ptr_mut(0) {
        // SAFETY: the pointer is the array's only value, valid for the program's run.
        unsafe { at.write(trace) };
    }
}
