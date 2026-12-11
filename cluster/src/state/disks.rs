//! The disks: what a caller sees of each disk, by id.

use super::kinds::Feeds;
use super::table::{Kind, NoIndexes};
use virtax_machine::proto as model;

/// The disks, by id: a disk is put once, under an id nothing else has
/// (`apply::new_disk`), written in place from then on, and taken out when it
/// is removed, alone or with the point it was frozen for. Blob order is the
/// order they were made in, which the control API's list answers in.
pub struct Disks;

impl Kind for Disks {
    const FIELD: &'static str = "disks";
    type Key = String;
    type Row = model::Disk;
    type Indexes = NoIndexes;

    fn key(row: &model::Disk) -> String {
        row.id.clone()
    }
}

/// A disk names no layer (its volume does), so its writes feed nothing.
impl Feeds for Disks {}
