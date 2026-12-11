//! The machines of a state, for the tests that build states and look into
//! them: read in blob order, written through the state.

use virtax_cluster::proto::{self, Placed};
use virtax_cluster::state::{Machines, State};

/// `rest` with `machines` put after any it has, in their order.
pub fn with(rest: proto::State, machines: impl IntoIterator<Item = Placed>) -> State {
    let mut state = State::from(rest);
    for machine in machines {
        put(&mut state, machine);
    }
    state
}

/// Puts `machine`, as the one write that makes a machine does.
pub fn put(state: &mut State, machine: Placed) {
    let Ok(_) = state.put::<Machines>(machine);
}
