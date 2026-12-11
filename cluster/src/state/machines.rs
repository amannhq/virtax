//! The machines, by id: the one write that makes one puts it last, so blob
//! order is the order they were made in, and settle_unplaced places those
//! that wait for room in that order (`apply::create_machine`). Every other
//! write changes a row where it stands; removing one keeps the order of the
//! rest.

use super::kinds::Feeds;
use super::table::{Field, Kind};
use crate::proto;

pub struct Machines;

/// The workers a machine's shape is given on: the one it is wanted running
/// or paused on, and the one it moves to, each once.
fn given_on(machine: &proto::Placed) -> Vec<String> {
    use virtax_machine::proto::Phase;
    let mut on = Vec::new();
    if matches!(machine.wanted(), Phase::Running | Phase::Paused)
        && let Some(worker) = machine.on.as_ref()
    {
        on.push(worker.clone());
    }
    if let Some(worker) = machine.moving.as_ref()
        && !on.contains(worker)
    {
        on.push(worker.clone());
    }
    on
}

crate::index!(
    /// A machine by each worker its shape is given on: placement counts a
    /// worker's given memory by it (`apply::place::given_to`), not by a walk
    /// of every machine.
    pub MachineGivenOn on Machines: String = |machine: &proto::Placed| given_on(machine)
);
crate::indexes!(pub MachineIndexes for Machines { MachineGivenOn });

impl Field for Machines {
    const FIELD: &'static str = "machines";
    type Key = String;
    type Row = proto::Placed;
}

impl Kind for Machines {
    type Indexes = MachineIndexes;

    fn key(row: &proto::Placed) -> String {
        row.id.clone()
    }
}

/// A machine names no layer: its regions are a kind of their own.
impl Feeds for Machines {}
