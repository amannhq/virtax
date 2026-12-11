//! How a machine's move goes, as the worker it is leaving tells it.

use std::time::Duration;

use virtax_client::api::machine as api;

use crate::ids::{MachineId, NodeName};
use crate::units::Bytes;
use crate::words::words;

words! {
    /// Where a move stands.
    MoveStep, "move step" {
        /// It is getting ready.
        Preparing => "preparing",
        /// The machine's memory is being sent, round by round, while it runs.
        CopyingMemory => "copying-memory",
        /// The machine is held still and switched over to the worker it moves to.
        SwitchingOver => "switching-over",
        /// It runs on the worker it moved to.
        Done => "done",
        /// The move was called off.
        Failed => "failed",
    }
}

/// How a move is going: [`MachineHandle::moving`](crate::MachineHandle::moving).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MoveProgress {
    /// The machine.
    pub machine: MachineId,
    /// The worker it leaves.
    pub from: NodeName,
    /// The worker it moves to.
    pub to: NodeName,
    /// Where the move stands.
    pub step: MoveStep,
    /// Which round of its memory has just been sent, from 0.
    pub round: Option<u32>,
    /// The memory still to send: it falls as rounds go by, and rises when the machine writes faster than it is copied.
    pub remaining: Option<Bytes>,
    /// How long the machine was held still for the switch, once that has happened.
    pub held_still: Option<Duration>,
    /// In plain words, why it failed: the words the cluster's events give for a move that is called off.
    pub why: Option<String>,
}

impl MoveProgress {
    pub(crate) fn from_wire(progress: api::MoveProgress) -> Self {
        Self {
            step: match progress.step() {
                api::move_progress::Step::Preparing => MoveStep::Preparing,
                api::move_progress::Step::CopyingMemory => MoveStep::CopyingMemory,
                api::move_progress::Step::SwitchingOver => MoveStep::SwitchingOver,
                api::move_progress::Step::Done => MoveStep::Done,
                api::move_progress::Step::Failed => MoveStep::Failed,
            },
            machine: progress.machine.into(),
            from: progress.from.into(),
            to: progress.to.into(),
            round: progress.round,
            remaining: progress.remaining.map(Bytes::new),
            held_still: progress.held_still.map(Duration::from_millis),
            why: progress.why,
        }
    }
}
