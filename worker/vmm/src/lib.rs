pub mod proto {
    tonic::include_proto!("virtax.vmm");

    pub const METHODS: &[(&str, &[&str])] = include!(concat!(env!("OUT_DIR"), "/methods.rs"));

    pub mod saved {
        tonic::include_proto!("virtax.vmm.saved");
    }
}

pub mod assets;
pub mod call;
pub mod fitting;
pub mod orders;
pub mod saved;
pub mod storage;
pub mod vm;

pub use proto::*;
