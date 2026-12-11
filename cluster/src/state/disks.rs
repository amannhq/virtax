//! The disks: what a caller sees of each disk, by id.

use super::kinds::Feeds;
use super::table::{Field, Kind, Table};
use virtax_machine::proto as model;

/// The disks, by id: a disk is put once, under an id nothing else has
/// (`apply::new_disk`), written in place from then on, and taken out when it
/// is removed, alone or with the point it was frozen for. Blob order is the
/// order they were made in, which the control API's list answers in.
pub struct Disks;

crate::index!(
    /// The disks neither ready nor failed: those a change can make ready by
    /// settling its copies, read after every change instead of every disk.
    pub DiskSettling on Disks: () = |disk: &model::Disk| (!disk.ready && disk.failed.is_none())
        .then_some(())
);
crate::index!(
    /// The ready disks that still keep the reason they waited, which the
    /// settle after every change forgets.
    pub DiskWaiting on Disks: () = |disk: &model::Disk| (disk.ready && disk.waiting.is_some())
        .then_some(())
);
/// Where a disk stands, as the disks gauge counts it: a failed disk is
/// failed whatever else it is, then a frozen one frozen, then ready, and
/// any other is being made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiskState {
    Making,
    Ready,
    Failed,
    Frozen,
}

impl DiskState {
    pub fn of(disk: &model::Disk) -> Self {
        match disk {
            model::Disk {
                failed: Some(_), ..
            } => Self::Failed,
            model::Disk { frozen: true, .. } => Self::Frozen,
            model::Disk { ready: true, .. } => Self::Ready,
            _ => Self::Making,
        }
    }
}

crate::index!(
    /// Every disk by where it stands, for the gauge's counts.
    pub DiskByState on Disks: DiskState = |disk: &model::Disk| Some(DiskState::of(disk))
);
crate::indexes!(pub DiskIndexes for Disks { DiskSettling, DiskWaiting, DiskByState });

impl Field for Disks {
    const FIELD: &'static str = "disks";
    type Key = String;
    type Row = model::Disk;
}

impl Kind for Disks {
    type Indexes = DiskIndexes;

    fn key(row: &model::Disk) -> String {
        row.id.clone()
    }
}

/// A disk names no layer (its volume does), so its writes feed nothing.
impl Feeds for Disks {}

impl Table<Disks> {
    /// The disks neither ready nor failed, in blob order.
    pub fn settling(&self) -> impl DoubleEndedIterator<Item = &model::Disk> {
        self.by_in_order::<DiskSettling>(..)
    }

    /// The ready disks that keep the reason they waited, in blob order.
    pub fn waiting(&self) -> impl DoubleEndedIterator<Item = &model::Disk> {
        self.by_in_order::<DiskWaiting>(..)
    }
}
