//! Replays a COPY of a node's keep (state.sqlite and log/) to what its log
//! has committed, by this build's rules, prints how far it came, and writes
//! the state, encoded, to OUT. It refuses a log purged past the kept state,
//! and a copy this build is held up on. Compare two such states with the
//! `same` example: they are compared decoded, since the state's maps encode
//! in no fixed order.
//!
//! cargo run --release -p virtax-cluster --example replay -- COPY_OF_KEEP OUT

use prost::Message;

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(keep), Some(out)) = (args.next(), args.next()) else {
        return Err(std::io::Error::other("replay COPY_OF_KEEP OUT"));
    };
    let (at, state) = virtax_cluster::raft::replay(std::path::Path::new(&keep)).await?;
    let encoded = state.encode_to_vec();
    std::fs::write(&out, &encoded)?;
    println!("at {at} bytes {}", encoded.len());
    Ok(())
}
