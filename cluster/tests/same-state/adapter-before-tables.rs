//! How the same_state test reaches a node's state at a commit before any
//! kind was held as a table (before #1048, at c99c70bf and earlier): a node
//! holds a `state::State` that wraps the agreed `proto::State`, keeps it as
//! that message's `encode_to_vec` and sends it whole the same way. `make`
//! puts this file in place of such a commit's own adapter.

use prost::Message;
use virtax_cluster::apply::{Outcome, apply_to};
use virtax_cluster::proto;
use virtax_cluster::state::State;

/// The state as a node holds it, with the bytes its keep writes.
pub struct Held(State);

impl Held {
    /// The agreed state as the keep writes it.
    pub fn encode(&self) -> Vec<u8> {
        self.0.agreed().encode_to_vec()
    }
}

/// The state a node holds, taken in from the agreed state written whole.
pub fn hold_whole(whole: &[u8]) -> Held {
    Held(State::from(
        proto::State::decode(whole).expect("a start the harness wrote reads"),
    ))
}

/// The state a node holds, taken in from the agreed state written whole, or
/// the words in which the build refuses it.
pub fn taken_in(whole: &[u8]) -> Result<Held, String> {
    proto::State::decode(whole)
        .map(|agreed| Held(State::from(agreed)))
        .map_err(|unread| unread.to_string())
}

/// `change` applied as a node applies it.
pub fn apply(held: &mut Held, change: proto::Change) -> Outcome {
    apply_to(&mut held.0, change)
}

/// The agreed state whole: the message itself.
pub type Whole = proto::State;

/// The agreed state `held` stands for, whole.
pub fn whole(held: &Held) -> Whole {
    held.0.agreed().clone()
}
