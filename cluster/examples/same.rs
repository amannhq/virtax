//! Whether two states written by the `replay` example are the same, decoded:
//! every list in the same order and every map with the same content. Prints
//! "same" and exits 0, or names the parts that differ and exits 1.
//!
//! cargo run --release -p virtax-cluster --example same -- A B

#![allow(
    deprecated,
    reason = "a tool that compares two agreed states read from files, field by field"
)]

use virtax_cluster::state::{Accounts, State};

fn read(path: &str) -> std::io::Result<State> {
    State::decode(&std::fs::read(path)?).map_err(std::io::Error::other)
}

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(a), Some(b)) = (args.next(), args.next()) else {
        return Err(std::io::Error::other("same A B"));
    };
    let (a, b) = (read(&a)?, read(&b)?);
    if a == b {
        println!("same");
        return Ok(());
    }
    let mut differ = Vec::new();
    macro_rules! part {
        ($($name:ident),*) => { $( if a.$name != b.$name { differ.push(stringify!($name)); } )* };
    }
    part!(
        rules,
        members,
        machines,
        networks,
        disks,
        points,
        ranges,
        ports,
        gateways,
        hosts,
        zones,
        certificates,
        own_names,
        stores,
        keys,
        challenges,
        volumes,
        segments,
        layers,
        taken,
        regions,
        sessions,
        attempts,
        pairings,
        making,
        images,
        image_names,
        listeners,
        control_builds,
        control_applies,
        reported,
        carried,
        point_on,
        credentials,
        pools,
        pool_sizes,
        called_off,
        asked_on
    );
    if a.table::<Accounts>() != b.table::<Accounts>() {
        differ.push("accounts");
    }
    println!("different: {}", differ.join(", "));
    std::process::exit(1);
}
