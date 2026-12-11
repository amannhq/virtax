//! The machines, by id: the one write that makes one puts it last, so blob
//! order is the order they were made in, and settle_unplaced places those
//! that wait for room in that order (`apply::create_machine`). Every other
//! write changes a row where it stands; removing one keeps the order of the
//! rest.

use virtax_machine::proto::{Phase, device, env_value};

use super::kinds::Feeds;
use super::table::{Field, Kind};
use crate::proto;

pub struct Machines;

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

fn devices(machine: &proto::Placed) -> impl Iterator<Item = &device::Kind> {
    machine
        .shape
        .iter()
        .flat_map(|shape| &shape.devices)
        .filter_map(|device| device.kind.as_ref())
}

crate::index!(
    /// The machines by the worker they are on.
    pub MachineOn on Machines: String = |machine: &proto::Placed| machine.on.clone()
);
crate::index!(
    /// The machines by the worker they are moving to.
    pub MachineMoving on Machines: String = |machine: &proto::Placed| machine.moving.clone()
);
crate::index!(
    /// The machines by the point they carry on from.
    pub MachineFrom on Machines: String = |machine: &proto::Placed| machine.from.clone()
);
crate::index!(
    /// The machines by each disk they have as a block.
    pub MachineDisk on Machines: String = |machine: &proto::Placed| devices(machine).filter_map(|kind| match kind {
        device::Kind::Block(block) => Some(block.disk.clone()),
        device::Kind::Net(_) => None,
    })
);
crate::index!(
    /// The machines by each address their nets have, as it is written.
    pub MachineAddress on Machines: String = |machine: &proto::Placed| devices(machine).filter_map(|kind| match kind {
        device::Kind::Net(net) => net.address.clone(),
        device::Kind::Block(_) => None,
    })
);
/// Whether a machine is on no worker and wanted running or paused: it waits
/// for room.
pub fn waits_for_room(machine: &proto::Placed) -> bool {
    machine.on.is_none() && matches!(machine.wanted(), Phase::Running | Phase::Paused)
}

fn environment(machine: &proto::Placed) -> Option<&virtax_machine::proto::Environment> {
    machine
        .inside
        .as_ref()
        .and_then(|inside| inside.environment.as_ref())
}

crate::index!(
    /// The machines a settle pass places or calls a move back for: those
    /// moving and those waiting for room.
    pub MachineUnsettled on Machines: () = |machine: &proto::Placed| {
        (machine.moving.is_some() || waits_for_room(machine)).then_some(())
    }
);
crate::index!(
    /// The machines hibernated on no worker that are wanted stopped.
    pub MachineHibernatedToStop on Machines: () = |machine: &proto::Placed| {
        (machine.phase() == Phase::Hibernated
            && machine.wanted() == Phase::Stopped
            && machine.on.is_none())
        .then_some(())
    }
);
crate::index!(
    /// The machines resting in a phase nothing carries them from.
    pub MachineStranded on Machines: () = |machine: &proto::Placed| {
        crate::apply::stranded(machine).then_some(())
    }
);
crate::index!(
    /// The stopped machines wanted running, by the point they carry on from.
    pub MachineStartingFrom on Machines: String = |machine: &proto::Placed| {
        (machine.phase() == Phase::Stopped && machine.wanted() == Phase::Running)
            .then(|| machine.from.clone())
            .flatten()
    }
);
crate::index!(
    /// The machines by each network their nets are on.
    pub MachineNetwork on Machines: String = |machine: &proto::Placed| devices(machine).filter_map(|kind| match kind {
        device::Kind::Net(net) => Some(net.network.clone()),
        device::Kind::Block(_) => None,
    })
);
crate::index!(
    /// The machines by each secret their environment names, as (store, name).
    pub MachineSecret on Machines: (String, String) = |machine: &proto::Placed| {
        environment(machine).into_iter().flat_map(|environment| {
            environment
                .env
                .values()
                .filter_map(|value| match &value.env_value {
                    Some(env_value::EnvValue::Secret(named)) => Some(named),
                    _ => None,
                })
                .chain(environment.files.iter().filter_map(|file| file.secret.as_ref()))
                .map(|named| (named.store.clone(), named.name.clone()))
        })
    }
);
crate::index!(
    /// The machines by each secret store their environment is taken from.
    pub MachineEnvFrom on Machines: String = |machine: &proto::Placed| {
        environment(machine)
            .into_iter()
            .flat_map(|environment| environment.env_from.iter().cloned())
    }
);
crate::indexes!(pub MachineIndexes for Machines {
    MachineOn,
    MachineMoving,
    MachineFrom,
    MachineDisk,
    MachineAddress,
    MachineUnsettled,
    MachineHibernatedToStop,
    MachineStranded,
    MachineStartingFrom,
    MachineNetwork,
    MachineSecret,
    MachineEnvFrom,
});
