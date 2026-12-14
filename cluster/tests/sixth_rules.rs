//! A node of the sixth rules, in a cluster still at the fifth, ends where
//! the fifth rules end over the same log: the changes only the sixth rules
//! know are refused there and change nothing, and the size a node says
//! with its build is dropped, as a build of the fifth drops a field it does
//! not know. Long generated logs, with those changes and sizes mixed in, are
//! applied as this build applies them and with those parts taken out, and
//! the outcome and the whole state compared after every change. (A build of
//! the fifth rules would not apply such a change at all: it holds the node,
//! as raft::machine's sixth_tests show; none is proposed before the sixth
//! rules are agreed.)

#![allow(deprecated, reason = "tests build and read agreed states whole")]
#![allow(dead_code, reason = "the harness's modules serve other tests too")]

use virtax_machine::proto as model;

#[path = "same_state/adapter.rs"]
mod adapter;
#[path = "same_state/canonical.rs"]
mod canonical;
#[path = "same_state/generator.rs"]
mod generator;

use virtax_cluster::apply::Outcome;
use virtax_cluster::proto::{self, Identify, SetLicense, Sized, change::Change};

const STEPS: usize = 600;
const SEEDS: [u64; 4] = [1, 2, 3, 4];

/// `changes` with a change only the sixth rules know after every seventh,
/// and a size with every build a node tells.
fn mixed(changes: Vec<proto::Change>) -> Vec<proto::Change> {
    let mut out = Vec::with_capacity(changes.len() * 8 / 7 + 1);
    for (at, mut change) in changes.into_iter().enumerate() {
        if let Some(Change::Built(built)) = change.change.as_mut() {
            built.size = Some(Sized {
                cpus: 8,
                memory_total: 32 << 30,
            });
        }
        out.push(change);
        let sixth = match at % 21 {
            6 => Some(Change::Identify(Identify {
                id: (0..16).collect(),
            })),
            13 => Some(Change::SetLicense(SetLicense {
                text: Some(String::from("virtax-lic1_a-text")),
            })),
            20 => Some(Change::SetLicense(SetLicense { text: None })),
            _ => None,
        };
        out.extend(sixth.map(|change| proto::Change {
            change: Some(change),
        }));
    }
    out
}

/// `change` as a build of the fifth rules reads it.
fn as_the_fifth_reads(change: &proto::Change) -> proto::Change {
    let bytes = prost::Message::encode_to_vec(change);
    let mut read = <proto::Change as prost::Message>::decode(bytes.as_slice())
        .expect("a change reads as itself");
    match read.change.as_mut() {
        Some(Change::Identify(_) | Change::SetLicense(_)) => read.change = None,
        Some(Change::Built(built)) => built.size = None,
        _ => {}
    }
    read
}

fn said(shape: &canonical::Shape, outcome: Outcome) -> Vec<u8> {
    match outcome {
        Outcome::Done(answer) => {
            let mut said = b"done ".to_vec();
            said.extend(answer.type_name.as_bytes());
            said.extend(canonical::canonical_message(
                shape,
                &answer.type_name,
                &answer.bytes,
            ));
            said
        }
        Outcome::Refused(refusal) => {
            let mut said = b"refused ".to_vec();
            said.extend(refusal.reason.as_bytes());
            said.extend(refusal.detail_type.as_bytes());
            said.extend(canonical::canonical_message(
                shape,
                &refusal.detail_type,
                &refusal.detail,
            ));
            said
        }
    }
}

#[test]
fn a_node_of_the_sixth_rules_at_the_fifth_ends_where_a_build_of_the_fifth_ends() {
    let pool = canonical::descriptors();
    let shape = canonical::Shape::of(&pool);
    std::thread::scope(|scope| {
        let shape = &shape;
        let runs: Vec<_> = SEEDS
            .iter()
            .map(|seed| {
                scope.spawn(move || {
                    let changes = mixed(generator::generated(*seed, STEPS, 5));
                    let start = generator::start(5, *seed);
                    let mut sixth = adapter::hold_whole(&start);
                    let mut fifth = adapter::hold_whole(&start);
                    let mut refused = 0;
                    for (at, change) in changes.iter().enumerate() {
                        let ours = said(shape, adapter::apply(&mut sixth, change.clone()));
                        let theirs = said(
                            shape,
                            adapter::apply(&mut fifth, as_the_fifth_reads(change)),
                        );
                        assert_eq!(ours, theirs, "seed {seed}: the outcome of change {at}");
                        assert_eq!(
                            canonical::canonical(shape, &adapter::whole(&sixth)),
                            canonical::canonical(shape, &adapter::whole(&fifth)),
                            "seed {seed}: the state after change {at}"
                        );
                        if matches!(
                            change.change,
                            Some(Change::Identify(_) | Change::SetLicense(_))
                        ) {
                            refused += 1;
                        }
                    }
                    assert!(refused > 0, "seed {seed} made changes of the sixth rules");
                })
            })
            .collect();
        for run in runs {
            run.join().expect("a run");
        }
    });
}
