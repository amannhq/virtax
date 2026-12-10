//! How the same_state test reaches a node's state: the only place it names
//! the types and calls that hold the state. Each side of a comparison
//! supplies its own: `make` runs the test in the commit before with that
//! commit's adapter when it has one, so a pull request that changes how a
//! node holds the state changes this file, and the commit before keeps its
//! own.

use virtax_cluster::apply::{Outcome, apply_to};
use virtax_cluster::proto;
use virtax_cluster::state::State;

/// The state as a node holds it.
pub type Held = State;

/// The state a node holds, made from the agreed state `whole`.
pub fn hold(whole: proto::State) -> Held {
    State::from(whole)
}

/// `change` applied as a node applies it.
pub fn apply(held: &mut Held, change: proto::Change) -> Outcome {
    apply_to(held, change)
}

/// The agreed state `held` stands for, whole, as its keep writes it: read
/// back from the bytes, so that every change's chain covers what is kept.
/// Bytes that are not, byte for byte, what prost writes for the state given
/// out whole, or a length the state does not write, give a state no build
/// leaves, so that the change after which they went wrong is the first that
/// differs.
pub fn whole(held: &Held) -> proto::State {
    let kept = held.encode();
    let given = held.clone().into_proto();
    if kept.len() != held.encoded_len() || kept != prost::Message::encode_to_vec(&given) {
        return proto::State {
            rules: u32::MAX,
            ..Default::default()
        };
    }
    prost::Message::decode(kept.as_slice()).expect("the kept state reads back")
}
