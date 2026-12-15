//! The seventh rules against the sixth, over long generated logs.
//!
//! A node of the seventh rules in a cluster still at the sixth ends where a
//! build of the sixth ends: what a change of the sixth says of a fabric is
//! dropped, as a build of the sixth drops a field it does not know, and the
//! one change only the seventh rules know is refused and changes nothing.
//!
//! A cluster at the seventh rules with no connected network works out,
//! change for change, the state and the outcome it worked out at the sixth:
//! the same log is applied from the same start at both, and the two are
//! compared after every change, the number of the rules aside.

#![allow(deprecated, reason = "tests build and read agreed states whole")]
#![allow(dead_code, reason = "the harness's modules serve other tests too")]

#[path = "same_state/adapter.rs"]
mod adapter;
#[path = "same_state/canonical.rs"]
mod canonical;
#[path = "same_state/generator.rs"]
mod generator;

use prost_reflect::{DynamicMessage, ReflectMessage};
use virtax_cluster::apply::Outcome;
use virtax_cluster::proto::{self, EndpointSaid, EndpointSeen, LinkSeen, change::Change};
use virtax_machine::proto as model;

const STEPS: usize = 600;
const SEEDS: [u64; 4] = [1, 2, 3, 4];

fn evpn() -> model::Extern {
    model::Extern {
        kind: Some(model::extern_::Kind::Evpn(model::Evpn {
            vni: 10042,
            import: vec![String::from("65000:10042")],
            export: vec![String::from("65000:10042")],
        })),
    }
}

/// `changes` with what only the seventh rules know of a fabric: every
/// network made connected, every network's targets changed, and a worker's
/// endpoint after every eleventh change.
fn mixed(changes: Vec<proto::Change>) -> Vec<proto::Change> {
    let mut out = Vec::with_capacity(changes.len() * 12 / 11 + 1);
    for (at, mut change) in changes.into_iter().enumerate() {
        match change.change.as_mut() {
            Some(Change::CreateNetwork(create)) => {
                create.extern_ = Some(evpn());
                create.own = Some(String::from("10.64.0.0/10"));
            }
            Some(Change::UpdateNetwork(update)) => {
                update.extern_ = Some(model::ExternChange {
                    kind: Some(model::extern_change::Kind::Evpn(model::EvpnChange {
                        import: Some(model::Targets {
                            targets: vec![String::from("65000:1")],
                        }),
                        export: None,
                    })),
                });
            }
            _ => {}
        }
        out.push(change);
        if at % 11 == 10 {
            out.push(proto::Change {
                change: Some(Change::EndpointSaid(EndpointSaid {
                    node: String::from("worker-1"),
                    endpoint: Some(EndpointSeen {
                        r#as: 65001,
                        endpoint: String::from("192.0.2.1"),
                        links: vec![LinkSeen {
                            link: String::from("eth9"),
                            up: true,
                        }],
                    }),
                })),
            });
        }
    }
    out
}

/// `changes` with every node saying its build applies the seventh rules
/// too: a node that cannot follow them is not let into a cluster at them.
fn of_builds_of_the_seventh(mut changes: Vec<proto::Change>) -> Vec<proto::Change> {
    let seventh = |applies: &mut Option<proto::Applies>| {
        if let Some(applies) = applies.as_mut()
            && applies.to == 6
        {
            applies.to = 7;
        }
    };
    for change in &mut changes {
        match change.change.as_mut() {
            Some(Change::Join(join)) => seventh(&mut join.applies),
            Some(Change::Built(built)) => seventh(&mut built.applies),
            _ => {}
        }
    }
    changes
}

/// `change` as a build of the sixth rules reads it.
fn as_the_sixth_reads(change: &proto::Change) -> proto::Change {
    let mut read = change.clone();
    match read.change.as_mut() {
        Some(Change::EndpointSaid(_)) => read.change = None,
        Some(Change::CreateNetwork(create)) => {
            create.extern_ = None;
            create.own = None;
        }
        Some(Change::UpdateNetwork(update)) => update.extern_ = None,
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

/// `outcome` with the rules a refusal of a node that cannot follow them
/// names left out: they are the cluster's, which differ by design.
fn but_the_agreed(outcome: Outcome) -> Outcome {
    match outcome {
        Outcome::Refused(mut refusal) if refusal.detail_type == "virtax.cluster.CannotFollow" => {
            let mut detail: proto::CannotFollow = refusal.decode().expect("its detail");
            detail.agreed = 0;
            refusal.detail = prost::Message::encode_to_vec(&detail);
            Outcome::Refused(refusal)
        }
        outcome => outcome,
    }
}

/// The state written out in the canonical form, with its rules left out.
fn but_the_rules(
    pool: &prost_reflect::DescriptorPool,
    shape: &canonical::Shape,
    whole: &adapter::Whole,
) -> Vec<u8> {
    let described = pool
        .get_message_by_name("virtax.cluster.State")
        .expect("the state's descriptor");
    let mut state = DynamicMessage::decode(
        described.clone(),
        prost::Message::encode_to_vec(whole).as_slice(),
    )
    .expect("the state reads");
    state.clear_field_by_name("rules");
    assert_eq!(state.descriptor().full_name(), "virtax.cluster.State");
    canonical::canonical(shape, &state)
}

fn in_runs(each: impl Fn(u64) + Sync) {
    std::thread::scope(|scope| {
        let each = &each;
        let runs: Vec<_> = SEEDS
            .iter()
            .map(|seed| scope.spawn(move || each(*seed)))
            .collect();
        for run in runs {
            run.join().expect("a run");
        }
    });
}

#[test]
fn a_node_of_the_seventh_rules_at_the_sixth_ends_where_a_build_of_the_sixth_ends() {
    let pool = canonical::descriptors();
    let shape = canonical::Shape::of(&pool);
    in_runs(|seed| {
        let changes = mixed(generator::generated(seed, STEPS, 6));
        let start = generator::start(6, seed);
        let mut seventh = adapter::hold_whole(&start);
        let mut sixth = adapter::hold_whole(&start);
        let mut fabric = 0;
        for (at, change) in changes.iter().enumerate() {
            let ours = said(&shape, adapter::apply(&mut seventh, change.clone()));
            let theirs = said(
                &shape,
                adapter::apply(&mut sixth, as_the_sixth_reads(change)),
            );
            assert_eq!(ours, theirs, "seed {seed}: the outcome of change {at}");
            assert_eq!(
                canonical::canonical(&shape, &adapter::whole(&seventh)),
                canonical::canonical(&shape, &adapter::whole(&sixth)),
                "seed {seed}: the state after change {at}"
            );
            fabric += usize::from(matches!(
                change.change,
                Some(Change::EndpointSaid(_) | Change::CreateNetwork(_))
            ));
        }
        assert!(fabric > 0, "seed {seed} said something of a fabric");
    });
}

#[test]
fn a_cluster_with_no_connected_network_works_out_at_the_seventh_rules_what_it_did_at_the_sixth() {
    let pool = canonical::descriptors();
    let shape = canonical::Shape::of(&pool);
    in_runs(|seed| {
        let changes = of_builds_of_the_seventh(generator::generated(seed, STEPS, 6));
        let mut sixth = adapter::hold_whole(&generator::start(6, seed));
        let mut seventh = adapter::hold_whole(&generator::start(7, seed));
        let mut done = 0;
        for (at, change) in changes.iter().enumerate() {
            let at_six = adapter::apply(&mut sixth, change.clone());
            done += usize::from(matches!(at_six, Outcome::Done(_)));
            assert_eq!(
                said(
                    &shape,
                    but_the_agreed(adapter::apply(&mut seventh, change.clone()))
                ),
                said(&shape, but_the_agreed(at_six)),
                "seed {seed}: the outcome of change {at}"
            );
            assert_eq!(
                but_the_rules(&pool, &shape, &adapter::whole(&seventh)),
                but_the_rules(&pool, &shape, &adapter::whole(&sixth)),
                "seed {seed}: the state after change {at}"
            );
        }
        assert!(
            done * 4 > changes.len(),
            "seed {seed}: most changes were done"
        );
    });
}
