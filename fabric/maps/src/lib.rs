#![no_std]

pub const LEARNED: &str = "fabric_learned";
// What the map holds at most, and BPF_F_NO_PREALLOC, which an LPM trie requires:
// the speaker makes the map in this shape when the loader has not.
pub const LEARNED_ENTRIES: u32 = 1 << 16;
pub const LEARNED_FLAGS: u32 = 1;
/// A route reached by more endpoints keeps eight: a map's value has a fixed size.
/// They are the first eight by endpoint address and then router address, so that
/// every host keeps the same eight.
pub const MOST_WAYS: usize = 8;

/// The key of the learned map: a routed network's VNI and a block, longest prefix
/// first. It holds what any of the cluster's networks of that VNI imports, less
/// each network's own range for that network alone, and only routes the fabric
/// gave under that same VNI. So it does not keep one network of a VNI from finding
/// another's range or machines: a packet program must never look an address of
/// the net's own range up here, where a miss would drop it.
///
/// A block is found only as an LPM key whose prefix length is 32 plus the block's
/// own length, over `vni` and then `address`: this holds no length of its own.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Reached {
    pub vni: u32,
    pub address: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Way {
    pub endpoint: [u8; 4],
    pub router: [u8; 6],
    pub _pad: [u8; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Ways {
    pub count: u32,
    pub ways: [Way; MOST_WAYS],
}

const _: () = assert!(core::mem::size_of::<Reached>() == 8);
const _: () = assert!(core::mem::size_of::<Way>() == 12);
const _: () = assert!(core::mem::size_of::<Ways>() == 100);

#[cfg(feature = "user")]
mod user {
    // SAFETY: each is repr(C), made only of byte arrays and u32s with explicit
    // padding fields, so every bit pattern is a valid value and none has gaps.
    unsafe impl aya::Pod for super::Reached {}
    // SAFETY: as above.
    unsafe impl aya::Pod for super::Way {}
    // SAFETY: as above.
    unsafe impl aya::Pod for super::Ways {}
}

#[must_use]
pub const fn router_address(endpoint: [u8; 4]) -> [u8; 6] {
    let [a, b, c, d] = endpoint;
    [0x02, 0x00, a, b, c, d]
}
