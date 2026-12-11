//! The machines of a state, for the tests that build states and look into
//! them: read in blob order, written through the state.

use virtax_cluster::proto::{self, Placed};
use virtax_cluster::state::{Machines, State};

/// `rest` with `machines` put after any it has, in their order.
pub fn with(rest: proto::State, machines: impl IntoIterator<Item = Placed>) -> State {
    let mut state = State::from(rest);
    for machine in machines {
        let Ok(_) = state.put::<Machines>(machine);
    }
    state
}

/// Changes the `at`th machine in blob order where it stands.
pub fn change(state: &mut State, at: usize, change: impl FnOnce(&mut Placed)) {
    let id = state
        .table::<Machines>()
        .in_order()
        .nth(at)
        .map(|machine| machine.id.clone())
        .expect("the state has that many machines");
    let Some(Ok(())) = state.update::<Machines, ()>(&id, change) else {
        panic!("the machine is there");
    };
}

/// Changes every machine where it stands.
pub fn change_each(state: &mut State, mut change: impl FnMut(&mut Placed)) {
    let ids: Vec<String> = state
        .table::<Machines>()
        .in_order()
        .map(|machine| machine.id.clone())
        .collect();
    for id in ids {
        let Some(Ok(())) = state.update::<Machines, ()>(&id, &mut change) else {
            panic!("the machine is there");
        };
    }
}
