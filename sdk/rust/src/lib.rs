#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod client;
mod disk;
pub mod error;
mod ids;
#[cfg(feature = "serde")]
mod json;
mod machine;
mod machines;
mod network;
mod point;
mod units;
mod wait;
mod wire;
mod words;

pub use client::{Api, ApiKey, Client, InvalidApi, NotASecret, Proof, SessionToken};
pub use disk::{
    CopyDisk, CreateDisk, Disk, DiskHandle, DiskState, Disks, FromImage, FromUrl, ImageSays,
    ListDisks, Password, UpdateDisk,
};
pub use error::{
    Class, Conflict, Error, Exhausted, Forbidden, Invalid, Limited, Missing, Transport,
    Unavailable, Unready,
};
pub use ids::{CredentialId, DiskId, MachineId, NetworkId, NodeName, PointId, StoreId};
pub use machine::{
    Action, Block, CalledOff, Device, Doing, Egress, Ended, EnvValue, Environment, Inside, Kind,
    Machine, Most, Net, Phase, Ports, Protocol, Rule, Run, SecretFile, SecretRef, Shape, Size,
    UsesService, Wanted, WhenItEnds,
};
pub use machines::{
    AddBlock, AddNet, Capture, CreateEfi, CreateFromPoint, CreateOci, Lifecycle, ListMachines,
    MachineHandle, Machines, Move, Resize, Stop, UpdateMachine,
};
pub use network::{CreateNetwork, ListNetworks, Network, NetworkHandle, Networks, UpdateNetwork};
pub use point::{ListPoints, Point, PointDisk, PointHandle, PointState, Points, UpdatePoint};
pub use units::Bytes;
pub use wait::{Arrival, Arriving, Watch};
pub use words::UnknownWord;
