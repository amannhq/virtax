//! The agreed state's eight maps across two builds: run by each build, it
//! shows that a state one writes, the other reads and writes again with the
//! very same entries. It names no type but the agreed state's, so the build
//! before the maps were tables runs it too.
//!
//! cargo run -p virtax-cluster --example maps_both_ways -- write OUT
//!     a state with every map filled (a value at its default in three of
//!     them, an entry with no key in one), written by this build
//! cargo run -p virtax-cluster --example maps_both_ways -- again IN OUT
//!     IN taken in by this build and written out again
//! cargo run -p virtax-cluster --example maps_both_ways -- same A B
//!     whether A and B hold the same state, read by prost's own map code

#![allow(deprecated, reason = "a tool that writes agreed states whole")]

use std::collections::HashMap;

use prost::Message;
use prost::encoding::{hash_map, message, string, uint64};
use prost_reflect::{DescriptorPool, DynamicMessage};
use virtax_cluster::proto;
use virtax_cluster::state::State;

fn number(field: &str) -> u32 {
    proto::STATE_FIELDS
        .iter()
        .find(|(name, _)| *name == field)
        .map(|(_, number)| *number)
        .expect("a field of the state")
}

fn strings(field: &str, entries: &[(&str, &str)], into: &mut Vec<u8>) {
    let map: HashMap<String, String> = entries
        .iter()
        .map(|(key, value)| (String::from(*key), String::from(*value)))
        .collect();
    hash_map::encode(
        string::encode,
        string::encoded_len,
        string::encode,
        string::encoded_len,
        number(field),
        &map,
        into,
    );
}

fn messages<M: Message + Default + PartialEq>(
    field: &str,
    entries: Vec<(&str, M)>,
    into: &mut Vec<u8>,
) {
    let map: HashMap<String, M> = entries
        .into_iter()
        .map(|(key, value)| (String::from(key), value))
        .collect();
    hash_map::encode(
        string::encode,
        string::encoded_len,
        message::encode,
        message::encoded_len,
        number(field),
        &map,
        into,
    );
}

/// The state every map filled, as prost writes it.
fn filled() -> Vec<u8> {
    let mut whole = proto::State {
        rules: 5,
        ..Default::default()
    }
    .encode_to_vec();
    strings(
        "control_builds",
        &[("ctl-0", "b0"), ("ctl-1", "b1"), ("", "b2")],
        &mut whole,
    );
    messages(
        "control_applies",
        vec![
            ("ctl-0", proto::Applies { from: 5, to: 5 }),
            ("ctl-1", proto::Applies::default()),
        ],
        &mut whole,
    );
    strings(
        "carried",
        &[("p1", "h1"), ("p2", "h1"), ("p3", "h2")],
        &mut whole,
    );
    strings("point_on", &[("p1", "w1"), ("p2", "w2")], &mut whole);
    messages(
        "pools",
        vec![
            (
                "w1",
                proto::WorkerPool {
                    stretches: vec![proto::PoolStretch {
                        pool: String::from("storage-1"),
                        from: 0,
                        to: 1 << 30,
                    }],
                    segment: 64 << 20,
                },
            ),
            ("w2", proto::WorkerPool::default()),
        ],
        &mut whole,
    );
    let sizes: HashMap<String, u64> = HashMap::from([
        (String::from("storage-1"), 1 << 40),
        (String::from("storage-2"), 0),
    ]);
    hash_map::encode(
        string::encode,
        string::encoded_len,
        uint64::encode,
        uint64::encoded_len,
        number("pool_sizes"),
        &sizes,
        &mut whole,
    );
    messages(
        "called_off",
        vec![
            (
                "m1",
                proto::CalledOff {
                    times: 2,
                    why: String::from("the other worker is full"),
                    ..Default::default()
                },
            ),
            ("m2", proto::CalledOff::default()),
        ],
        &mut whole,
    );
    strings("asked_on", &[("m3", "w2"), ("m4", "w1")], &mut whole);
    whole
}

fn read(path: &str) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|failed| panic!("{path}: {failed}"))
}

fn taken_in(bytes: &[u8]) -> State {
    State::decode(bytes).expect("this build takes the state in")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["write", out] => std::fs::write(out, taken_in(&filled()).encode()).expect("written"),
        ["again", input, out] => {
            std::fs::write(out, taken_in(&read(input)).encode()).expect("written");
        }
        ["same", a, b] => {
            let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            let files = protox::compile(
                ["virtax/cluster/cluster.proto"],
                [here.join("proto"), here.join("../machine/proto")],
            )
            .expect("the protocol compiles");
            let pool = DescriptorPool::from_file_descriptor_set(files).expect("its descriptors");
            let descriptor = pool
                .get_message_by_name("virtax.cluster.State")
                .expect("the state");
            let (a, b) = (read(a), read(b));
            let prost_reads = |bytes: &[u8]| {
                DynamicMessage::decode(descriptor.clone(), bytes).expect("prost reads it")
            };
            let filled = prost_reads(&filled());
            let same = prost_reads(&a) == prost_reads(&b) && prost_reads(&a) == filled;
            let taken = taken_in(&a) == taken_in(&b);
            println!("same entries as written: {same}; taken in alike by this build: {taken}");
            std::process::exit(i32::from(!(same && taken)));
        }
        _ => {
            eprintln!("maps_both_ways write OUT | again IN OUT | same A B");
            std::process::exit(2);
        }
    }
}
