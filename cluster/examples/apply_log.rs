//! Applies a log of changes (each a length-delimited encoded Change) to an
//! empty state at the given rules, by this build's apply, and writes the
//! state, encoded, to STATE and what each change came to, one line each
//! ("done" or the refusal's detail type), to OUTCOMES. Run by two builds over
//! one log, the two outputs must be the same: compare the states decoded
//! with the `same` example. With CHAIN it writes there, in hex, the chain of
//! SHA-256 digests over each change's outcome line and the parts of the state
//! it left that hold no map (the pool's places, the layers, the volumes, the
//! points taken and the machines' regions), encoded: two builds that leave
//! the same chain left those parts the same after every change. A map is
//! encoded in no set order, so the state encoded whole is not compared so.
//!
//! cargo run -p virtax-cluster --example apply_log -- LOG RULES STATE OUTCOMES [CHAIN]

#![allow(
    deprecated,
    reason = "a tool that writes agreed states read and applied whole"
)]
use prost::Message;
use sha2::{Digest, Sha256};
use virtax_cluster::apply::{Outcome, apply};
use virtax_cluster::proto::{Change, State};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (log, rules, state_at, outcomes_at, chain_at) = match args.as_slice() {
        [log, rules, state, outcomes] => (log, rules, state, outcomes, None),
        [log, rules, state, outcomes, chain] => (log, rules, state, outcomes, Some(chain)),
        _ => {
            return Err(std::io::Error::other(
                "apply_log LOG RULES STATE OUTCOMES [CHAIN]",
            ));
        }
    };
    let rules: u32 = rules.parse().map_err(std::io::Error::other)?;
    let bytes = std::fs::read(log)?;
    let mut rest = bytes.as_slice();
    let mut state = State {
        rules,
        ..Default::default()
    };
    let mut outcomes = String::new();
    let mut chain = [0u8; 32];
    while !rest.is_empty() {
        let change = Change::decode_length_delimited(&mut rest).map_err(std::io::Error::other)?;
        let line = match apply(&mut state, change) {
            Outcome::Done(_) => String::from("done"),
            Outcome::Refused(refusal) => refusal.detail_type,
        };
        if chain_at.is_some() {
            let mut next = Sha256::new();
            next.update(chain);
            next.update(line.as_bytes());
            next.update(without_maps(&state).encode_to_vec());
            chain = next.finalize().into();
        }
        outcomes.push_str(&line);
        outcomes.push('\n');
    }
    if let Some(chain_at) = chain_at {
        let hex: String = chain.iter().map(|byte| format!("{byte:02x}")).collect();
        std::fs::write(chain_at, hex)?;
    }
    std::fs::write(state_at, state.encode_to_vec())?;
    std::fs::write(outcomes_at, outcomes)?;
    Ok(())
}

/// The parts of `state` that hold no map, as a state of their own.
fn without_maps(state: &State) -> State {
    State {
        segments: state.segments.clone(),
        layers: state.layers.clone(),
        volumes: state.volumes.clone(),
        taken: state.taken.clone(),
        regions: state.regions.clone(),
        ..Default::default()
    }
}
