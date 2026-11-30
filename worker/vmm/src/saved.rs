use prost::Message;

use crate::proto::saved::State;

const MAGIC: &[u8; 8] = b"virtax-s";
pub const VERSION: u32 = 1;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Undecodable {
    #[error("it is not a state a vmm saved")]
    Foreign,
    #[error("it was saved in version {0} of the state, and this vmm reads only version {VERSION}")]
    Version(u32),
    #[error("it is damaged: {0}")]
    Damaged(String),
}

pub fn encode(state: &State) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(MAGIC.len() + 4 + state.encoded_len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&VERSION.to_le_bytes());
    state
        .encode(&mut bytes)
        .expect("a Vec grows to hold the state");
    bytes
}

pub fn decode(bytes: &[u8]) -> Result<State, Undecodable> {
    let rest = bytes.strip_prefix(MAGIC).ok_or(Undecodable::Foreign)?;
    let (version, body) = rest.split_first_chunk::<4>().ok_or(Undecodable::Foreign)?;
    let version = u32::from_le_bytes(*version);
    if version != VERSION {
        return Err(Undecodable::Version(version));
    }
    State::decode(body).map_err(|error| Undecodable::Damaged(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_reads_back_as_it_was_saved() {
        let state = State {
            cpus: 2,
            memory: 1 << 30,
            ..State::default()
        };
        assert_eq!(decode(&encode(&state)), Ok(state));
    }

    #[test]
    fn another_version_is_refused_before_it_is_read() {
        let mut bytes = encode(&State::default());
        bytes[MAGIC.len()..MAGIC.len() + 4].copy_from_slice(&(VERSION + 1).to_le_bytes());
        assert_eq!(decode(&bytes), Err(Undecodable::Version(VERSION + 1)));
        assert_eq!(decode(b"something else"), Err(Undecodable::Foreign));
    }
}
