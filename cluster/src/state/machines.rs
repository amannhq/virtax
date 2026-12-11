//! The machines, by id: the one write that makes one puts it last, so blob
//! order is the order they were made in, and settle_unplaced places those
//! that wait for room in that order (`apply::create_machine`). Every other
//! write changes a row where it stands; removing one keeps the order of the
//! rest.

use super::kinds::Feeds;
use super::table::{Field, Kind, NoIndexes};
use crate::proto;

pub struct Machines;

impl Field for Machines {
    const FIELD: &'static str = "machines";
    type Key = String;
    type Row = proto::Placed;
}

impl Kind for Machines {
    type Indexes = NoIndexes;

    fn key(row: &proto::Placed) -> String {
        row.id.clone()
    }
}

/// A machine names no layer: its regions are a kind of their own.
impl Feeds for Machines {}
