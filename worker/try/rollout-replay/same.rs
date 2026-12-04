//! worker/try/rollout's replay step, for a build whose cluster crate has no `same` example of its own: whether
//! two states written by `replay` are the same state, decoded with this build's types and compared field by field
//! (maps by their content, lists by order). Prints "same" and exits 0, or "different: ..." and exits 1.
//!
//! cargo run --release -p virtax-cluster --example same -- A B
use prost::Message;

fn main() -> std::io::Result<()> {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    let [a, b] = paths.as_slice() else {
        return Err(std::io::Error::other("same A B"));
    };
    let read = |path: &String| -> std::io::Result<virtax_cluster::proto::State> {
        virtax_cluster::proto::State::decode(std::fs::read(path)?.as_slice()).map_err(std::io::Error::other)
    };
    let (first, second) = (read(a)?, read(b)?);
    if first == second {
        println!("same");
        return Ok(());
    }
    let (x, y) = (format!("{first:#?}"), format!("{second:#?}"));
    let line = x.lines().zip(y.lines()).find(|(p, q)| p != q).map(|(p, q)| format!("{p} | {q}"));
    println!("different: {}", line.unwrap_or_else(|| String::from("one state is longer")));
    std::process::exit(1)
}
