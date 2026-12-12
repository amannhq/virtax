//! The machines of a state, for the tests that build states and look into
//! them: read in blob order, written through the state.

use super::{Machines, State, proto};

/// Every machine, in blob order, copied.
pub fn machines(state: &State) -> Vec<proto::Placed> {
    state.table::<Machines>().in_order().cloned().collect()
}

/// The `at`th machine in blob order, copied.
pub fn machine(state: &State, at: usize) -> proto::Placed {
    state
        .table::<Machines>()
        .in_order()
        .nth(at)
        .cloned()
        .expect("the state has that many machines")
}

/// `rest` with `machines` put after any it has, in their order.
pub fn with(rest: proto::State, machines: impl IntoIterator<Item = proto::Placed>) -> State {
    let mut state = State::from(rest);
    for machine in machines {
        put(&mut state, machine);
    }
    state
}

/// Puts `machine`, as the one write that makes a machine does.
pub fn put(state: &mut State, machine: proto::Placed) {
    let Ok(_) = state.put::<Machines>(machine);
}

/// Changes the machine `id` where it stands.
pub fn change_of(state: &mut State, id: &str, change: impl FnOnce(&mut proto::Placed)) {
    let Some(Ok(())) = state.update::<Machines, ()>(&String::from(id), change) else {
        panic!("the machine {id} is there");
    };
}

/// Changes the `at`th machine in blob order where it stands.
pub fn change(state: &mut State, at: usize, change: impl FnOnce(&mut proto::Placed)) {
    let id = machine(state, at).id;
    let Some(Ok(())) = state.update::<Machines, ()>(&id, change) else {
        panic!("the machine is there");
    };
}
