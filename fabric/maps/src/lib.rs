#![no_std]

pub const LEARNED: &str = "fabric_learned";
/// A route reached by more endpoints keeps eight: a map's value has a fixed size.
/// They are the first eight by endpoint address and then router address, so that
/// every host keeps the same eight.
pub const MOST_WAYS: usize = 8;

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
