//! Applies a log of changes (each a length-delimited encoded Change) to an
//! empty state at the given rules, by this build's apply, and writes the
//! state, encoded, to STATE and what each change came to, one line each
//! ("done" or the refusal's detail type), to OUTCOMES. Run by two builds over
//! one log, the two outputs must be the same: compare the states decoded
//! with the `same` example.
//!
//! cargo run -p virtax-cluster --example apply_log -- LOG RULES STATE OUTCOMES

use prost::Message;
use virtax_cluster::apply::{Outcome, apply};
use virtax_cluster::proto::{Change, State};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [log, rules, state_at, outcomes_at] = args.as_slice() else {
        return Err(std::io::Error::other("apply_log LOG RULES STATE OUTCOMES"));
    };
    let rules: u32 = rules.parse().map_err(std::io::Error::other)?;
    let bytes = std::fs::read(log)?;
    let mut rest = bytes.as_slice();
    let mut state = State {
        rules,
        ..Default::default()
    };
    let mut outcomes = String::new();
    while !rest.is_empty() {
        let change = Change::decode_length_delimited(&mut rest).map_err(std::io::Error::other)?;
        let line = match apply(&mut state, change) {
            Outcome::Done(_) => String::from("done"),
            Outcome::Refused(refusal) => refusal.detail_type,
        };
        outcomes.push_str(&line);
        outcomes.push('\n');
    }
    std::fs::write(state_at, state.encode_to_vec())?;
    std::fs::write(outcomes_at, outcomes)?;
    Ok(())
}
