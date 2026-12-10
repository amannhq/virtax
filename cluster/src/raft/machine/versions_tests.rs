//! Readers holding versions of the state against the one writer, compared
//! with the same changes applied on one thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::Shared;
use crate::apply::apply_to;
use crate::proto;
use crate::state::State;

fn change(n: u64) -> proto::Change {
    let issuer = format!("i{}", (n * 7919) % 97);
    proto::Change {
        change: Some(match n % 5 {
            0 => proto::change::Change::Join(proto::JoinNode {
                name: format!("w{n}"),
                at: format!("10.0.{}.{}", n / 200, n % 200),
                kind: proto::NodeKind::Worker as i32,
                applies: Some(crate::APPLIES),
            }),
            _ => proto::change::Change::AcmeAccount(proto::AcmeAccount {
                issuer,
                directory: format!("https://x.example/{}", n % 3),
                credentials: n.to_le_bytes().to_vec(),
            }),
        }),
    }
}

#[test]
fn readers_see_each_version_whole_as_one_thread_made_it_and_never_changing() {
    const CHANGES: u64 = 1_500;
    let start = proto::State {
        rules: 4,
        ..Default::default()
    };
    let mut model = vec![start.clone()];
    let mut alone = State::from(start.clone());
    for n in 0..CHANGES {
        let _ = apply_to(&mut alone, change(n));
        model.push(alone.whole());
    }
    let model = Arc::new(model);
    let shared = Arc::new(Shared::holding(start.clone()));
    shared.hand(0, start);
    let done = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let (shared, model, done) =
                (Arc::clone(&shared), Arc::clone(&model), Arc::clone(&done));
            std::thread::spawn(move || {
                let mut held = Vec::new();
                let mut seen = 0usize;
                while !done.load(Ordering::Acquire) {
                    let current = shared.current();
                    let at = current.at.0 as usize;
                    assert_eq!(
                        current.state.whole(),
                        model[at],
                        "the version at {at} is what one thread made"
                    );
                    if seen.is_multiple_of(50) {
                        held.push((at, current.state));
                    }
                    seen += 1;
                }
                for (at, state) in held {
                    assert_eq!(
                        state.whole(),
                        model[at],
                        "a version held at {at} never changed"
                    );
                }
                seen
            })
        })
        .collect();
    let mut state = State::from(model[0].clone());
    for n in 0..CHANGES {
        let _ = apply_to(&mut state, change(n));
        shared.hand(n + 1, state.clone());
    }
    done.store(true, Ordering::Release);
    let seen: usize = readers
        .into_iter()
        .map(|reader| reader.join().expect("a reader saw only whole versions"))
        .sum();
    assert!(seen > 0, "the readers read");
}
