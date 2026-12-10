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
    let differ = differing(&read(&a)?, &read(&b)?);
    if differ.is_empty() {
        println!("same");
        return Ok(());
    }
    println!("different: {}", differ.join(", "));
    std::process::exit(1);
}

/// The parts in which `a` and `b` differ, by field; none when they are the
/// same state, its tables included.
fn differing(a: &State, b: &State) -> Vec<&'static str> {
    if a == b {
        return Vec::new();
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
    differ
}

#[cfg(test)]
mod tests {
    use virtax_cluster::proto;
    use virtax_cluster::state::{Accounts, State};

    fn with(issuer: &str) -> State {
        let mut state = State::from(proto::State {
            rules: 4,
            ..Default::default()
        });
        let Ok(_) = state.put::<Accounts>(proto::AcmeAccount {
            issuer: issuer.into(),
            directory: String::from("https://x.example/dir"),
            credentials: vec![1],
        });
        State::decode(&state.encode()).expect("read back")
    }

    #[test]
    fn two_states_that_differ_in_their_accounts_alone_are_different() {
        assert_eq!(
            super::differing(&with("le"), &with("le")),
            Vec::<&str>::new()
        );
        assert_eq!(super::differing(&with("le"), &with("zs")), ["accounts"]);
    }

    #[test]
    fn a_state_is_read_with_its_accounts() {
        let path = std::env::temp_dir().join(format!("same-{}.state", std::process::id()));
        std::fs::write(&path, with("le").encode()).expect("written");
        let read = super::read(path.to_str().expect("a path")).expect("read");
        std::fs::remove_file(&path).expect("removed");
        assert_eq!(read.table::<Accounts>().len(), 1);
    }
}
