//! The two runs every part of the fifth rules is proven by: each of
//! same_state's generated logs applied from its start at the fourth rules
//! once with the cluster at the fourth rules throughout, and again raised
//! to the fifth at a step (before the first change, after the last, and at
//! one step drawn from the seed). After every change both runs give the
//! same outcome and the same state, written out the one way, but for the
//! rules themselves and for what [`DIFFERING`] lists. A kind held as a
//! table is compared as its line of [`ORDERS`] says: its rows in the order
//! they stand, or as a set where its order decides nothing; what is still
//! in the rest is compared as it stands.
//!
//! The log is the one the generator makes for the fifth rules, the same in
//! both runs: its nodes say they apply up to the fifth, so a node that can
//! follow the cluster at the fourth can follow it at the fifth too, but the
//! one its coverage makes of a build of the fourth, which only run A lets
//! in ([`DIFFERING`]); and what names the agreed rules (the rules field, a
//! CannotFollow's agreed rules) is not compared.

#![allow(deprecated, reason = "tests build and read agreed states whole")]

#[allow(dead_code, reason = "the harness's adapter, of which this uses a part")]
#[path = "same_state/adapter.rs"]
mod adapter;
#[path = "same_state/canonical.rs"]
mod canonical;
#[path = "same_state/generator.rs"]
mod generator;

use prost::Message;
use sha2::{Digest, Sha256};
use virtax_cluster::apply::Outcome;
use virtax_cluster::proto;
use virtax_cluster::state::{State, Tables};
use virtax_machine::proto as model;

const SEEDS: [u64; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 9];
const STEPS: usize = 1_500;
const BELOW: u32 = 4;

/// The rules the log is made for: the fifth.
const ABOVE: u32 = BELOW + 1;
/// The agreed state's field that names its rules, which the raise changes.
const AGREED_FIELD: u32 = 39;

fn steps(seed: u64) -> usize {
    match seed {
        9 => 0,
        _ => STEPS,
    }
}

/// How a held kind's rows are compared between the two runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    /// In the order they stand: the kind's order decides an outcome and
    /// still waits for its carrier (`rules::fifth::WAITING`), so the raise
    /// leaves it as it was put.
    Standing,
    /// As a set: the raise puts the kind in key order, and its order
    /// decides nothing but what [`DIFFERING`] lists.
    Free,
    /// Not as rows: an order kept beside its kind, written from the raise
    /// on and in run B alone. What it must say is compared instead: the
    /// kind's taken order in run B is its order in run A ([`taken`]).
    Beside,
    /// The pool's places, as a set, without the free ones: from the fifth
    /// rules a free place is left out of the listing the raise writes (the
    /// store keeps the places by runs), while one given back after it stays
    /// listed free; both say the place is free.
    Places,
}

/// Every kind held as a table, by field, with how its rows are compared.
const ORDERS: &[(&str, Order)] = &[
    ("members", Order::Free),
    ("machines", Order::Free),
    ("networks", Order::Free),
    ("disks", Order::Free),
    ("points", Order::Free),
    ("ranges", Order::Free),
    ("ports", Order::Free),
    ("gateways", Order::Free),
    ("hosts", Order::Free),
    ("zones", Order::Free),
    ("certificates", Order::Free),
    ("own_names", Order::Free),
    ("stores", Order::Free),
    ("keys", Order::Free),
    ("challenges", Order::Free),
    ("accounts", Order::Free),
    ("volumes", Order::Free),
    ("segments", Order::Places),
    ("layers", Order::Free),
    ("taken", Order::Free),
    ("regions", Order::Free),
    ("sessions", Order::Free),
    ("people", Order::Free),
    ("attempts", Order::Free),
    ("pairings", Order::Free),
    ("making", Order::Free),
    ("images", Order::Free),
    ("listeners", Order::Free),
    ("control_builds", Order::Free),
    ("reported", Order::Free),
    ("carried", Order::Free),
    ("point_on", Order::Free),
    ("credentials", Order::Free),
    ("pools", Order::Free),
    ("pool_sizes", Order::Free),
    ("called_off", Order::Free),
    ("asked_on", Order::Free),
    ("control_applies", Order::Free),
    ("members_taken", Order::Beside),
    ("counted", Order::Beside),
    ("networks_taken", Order::Beside),
    ("ports_taken", Order::Beside),
    ("gateways_taken", Order::Beside),
    ("machines_taken", Order::Beside),
    ("hosts_taken", Order::Beside),
    ("zones_taken", Order::Beside),
    ("certificates_taken", Order::Beside),
    ("stores_taken", Order::Beside),
    ("keys_taken", Order::Beside),
    ("credentials_taken", Order::Beside),
    ("points_taken", Order::Beside),
    ("disks_taken", Order::Beside),
];

/// The order every ordered kind's things are taken in, keys as written
/// out: the same walk, `State::taken_order`, in both runs, so a list of the
/// control API answers them in this order in both.
fn taken(state: &virtax_cluster::state::State) -> Vec<u8> {
    use virtax_cluster::state::{
        Certificates, Credentials, Disks, Gateways, Hosts, Keys, Kind, Machines, Members, Networks,
        Points, Ports, Stores, Zones,
    };
    let mut out = Vec::new();
    let keys = state
        .taken_order::<Members>()
        .map(<Members as Kind>::key)
        .chain(state.taken_order::<Machines>().map(<Machines as Kind>::key))
        .chain(state.taken_order::<Networks>().map(<Networks as Kind>::key))
        .chain(state.taken_order::<Disks>().map(<Disks as Kind>::key))
        .chain(state.taken_order::<Points>().map(<Points as Kind>::key))
        .chain(state.taken_order::<Ports>().map(<Ports as Kind>::key))
        .chain(state.taken_order::<Gateways>().map(<Gateways as Kind>::key))
        .chain(state.taken_order::<Hosts>().map(<Hosts as Kind>::key))
        .chain(state.taken_order::<Zones>().map(<Zones as Kind>::key))
        .chain(
            state
                .taken_order::<Certificates>()
                .map(<Certificates as Kind>::key),
        )
        .chain(state.taken_order::<Stores>().map(<Stores as Kind>::key))
        .chain(state.taken_order::<Keys>().map(<Keys as Kind>::key))
        .chain(
            state
                .taken_order::<Credentials>()
                .map(<Credentials as Kind>::key),
        );
    for key in keys {
        out.extend_from_slice(&(key.len() as u64).to_be_bytes());
        out.extend_from_slice(key.as_bytes());
    }
    out
}

/// A difference between the two runs that a part of the fifth rules makes
/// on purpose: the kind of change whose outcome or state differs from the
/// raise on, what differs in the spec's words, the pull request that makes
/// it, and the test that shows it where the generated logs never make it.
/// Once a run differs where a line allows, it is compared no further.
struct Differing {
    change: &'static str,
    what: &'static str,
    by: &'static str,
    shown_by: Option<&'static str>,
}

const DIFFERING: &[Differing] = &[
    Differing {
        change: "BringBack",
        what: "a bring-back names the arrival it asked about and is refused for any other",
        by: "rules 5, moves",
        shown_by: Some(
            "apply::switch_tests::from_the_fifth_rules_a_bring_back_is_refused_unless_it_names_the_arrival",
        ),
    },
    Differing {
        change: "TakePairing",
        what: "a session that has ended removed by an agreed change",
        by: "rules 5, sessions",
        shown_by: Some(
            "apply::waiting::tests::from_the_fifth_rules_a_waiting_change_removes_the_sessions_that_ended",
        ),
    },
    Differing {
        change: "ApprovePairing",
        what: "a session that has ended removed by an agreed change",
        by: "rules 5, sessions",
        shown_by: Some(
            "apply::waiting::tests::from_the_fifth_rules_a_waiting_change_removes_the_sessions_that_ended",
        ),
    },
    Differing {
        change: "Pair",
        what: "a session that has ended removed by an agreed change",
        by: "rules 5, sessions",
        shown_by: Some(
            "apply::waiting::tests::from_the_fifth_rules_a_waiting_change_removes_the_sessions_that_ended",
        ),
    },
    Differing {
        change: "TakeSignIn",
        what: "a session that has ended removed by an agreed change",
        by: "rules 5, sessions",
        shown_by: Some(
            "apply::waiting::tests::from_the_fifth_rules_a_waiting_change_removes_the_sessions_that_ended",
        ),
    },
    Differing {
        change: "BeginSignIn",
        what: "a session that has ended removed by an agreed change",
        by: "rules 5, sessions",
        shown_by: Some(
            "apply::waiting::tests::from_the_fifth_rules_a_waiting_change_removes_the_sessions_that_ended",
        ),
    },
    Differing {
        change: "Reported::Dropped",
        what: "a frozen layer that was never written recorded empty and whole when its disk is let go",
        by: "rules 5, the pool",
        shown_by: Some(
            "apply::fifth_tests::a_frozen_layer_never_written_is_recorded_empty_and_whole_when_its_disk_is_let_go",
        ),
    },
    Differing {
        change: "Reported::Whole",
        what: "a disk said doubtful when a layer it shares names a place another layer holds",
        by: "rules 5, the pool",
        shown_by: Some(
            "apply::whole_tests::a_whole_naming_another_layers_place_leaves_its_disks_and_points_doubtful_from_the_fifth_rules",
        ),
    },
    Differing {
        change: "Join",
        what: "a node whose build applies rules no newer than the fourth is not let in once the cluster is at rules 5: it is refused as one that cannot follow, and held",
        by: "raise-five-frame",
        shown_by: Some(
            "rules::fifth::tests::a_node_of_the_fourth_rules_cannot_join_a_cluster_at_the_fifth",
        ),
    },
    Differing {
        change: "RemoveDisk",
        what: "which of several disks waiting for one image makes it once its maker goes: the first by key",
        by: "raise-key-order",
        shown_by: Some(
            "rules::fifth::tests::the_next_maker_of_an_image_is_the_first_disk_by_key_from_the_fifth_rules",
        ),
    },
    Differing {
        change: "CreateMachine",
        what: "where a machine's disks are open on, or held by, more than one worker, the first of them in the order the machine has its blocks, its boot disk before the others, says which worker the machine goes to and which disk a waiting machine names",
        by: "raise-key-order",
        shown_by: Some(
            "apply::fifth_tests::where_a_machine_goes_is_said_by_its_boot_disk_first_from_the_fifth_rules",
        ),
    },
    Differing {
        change: "CreateNetwork",
        what: "which network a refusal names when a range overlaps several: the first of them by key",
        by: "raise-frame-delta",
        shown_by: Some(
            "apply::fifth_tests::a_range_taken_by_several_networks_names_the_first_by_key_from_the_fifth_rules",
        ),
    },
    Differing {
        change: "Reported::Empty",
        what: "which refusal a report that a layer is empty gets, where several disks stand on it: the first of them by key",
        by: "raise-key-order",
        shown_by: Some(
            "apply::fifth_tests::an_empty_layer_is_refused_for_the_first_of_its_disks_by_key_from_the_fifth_rules",
        ),
    },
    Differing {
        change: "CreateNetwork",
        what: "which network a refusal names when a range overlaps several: the first of them by key",
        by: "p3-all",
        shown_by: Some(
            "apply::public::networks_tests::a_range_taken_by_two_networks_names_the_first_by_key_from_the_fifth_rules",
        ),
    },
    Differing {
        change: "HoldAddresses",
        what: "what there may be only one of: an address that another node holds is not taken in for a second",
        by: "p3-all",
        shown_by: Some(
            "apply::ranges_tests::an_address_held_by_one_node_is_taken_in_by_no_other_from_the_fifth_rules",
        ),
    },
    Differing {
        change: "HoldAddresses",
        what: "the order of the records of one name in a zone's answer: the name servers' addresses by the nodes' keys",
        by: "p3-all",
        shown_by: Some(
            "apply::public::networks_tests::name_servers_answer_in_the_order_of_the_nodes_keys_from_the_fifth_rules",
        ),
    },
];

/// A whole agreed state's bytes, as a message the canonical form reads.
#[derive(Debug, Clone, Default, PartialEq)]
struct Raw(Vec<u8>);

impl Message for Raw {
    fn encode_raw(&self, into: &mut impl prost::bytes::BufMut) {
        into.put_slice(&self.0);
    }

    fn merge_field(
        &mut self,
        number: u32,
        wire: prost::encoding::WireType,
        from: &mut impl prost::bytes::Buf,
        context: prost::encoding::DecodeContext,
    ) -> Result<(), prost::DecodeError> {
        prost::encoding::skip_field(wire, number, from, context)
    }

    fn encoded_len(&self) -> usize {
        self.0.len()
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

/// What the comparison needs of the protocol: the canonical shape, and for
/// each held kind its field number, its record's message and its order.
struct Compared {
    pool: prost_reflect::DescriptorPool,
    shape: canonical::Shape,
    held: Vec<(u32, String, Order)>,
}

impl Compared {
    fn new() -> Self {
        let pool = canonical::descriptors();
        let state = pool
            .get_message_by_name("virtax.cluster.State")
            .expect("the agreed state");
        let held = ORDERS
            .iter()
            .map(|(name, order)| {
                let field = state.get_field_by_name(name).expect("a field of the state");
                let prost_reflect::Kind::Message(row) = field.kind() else {
                    panic!("{name} holds no messages");
                };
                (field.number(), row.full_name().to_owned(), *order)
            })
            .collect();
        Self {
            shape: canonical::Shape::of(&pool),
            pool,
            held,
        }
    }

    /// `whole`, an agreed state's bytes, written out for the comparison:
    /// the rest without its rules in the canonical form, then each held
    /// kind's records written out the one way, in the order they stand or
    /// sorted, as [`ORDERS`] says.
    fn state(&self, whole: &[u8]) -> Vec<u8> {
        let mut rest = Vec::new();
        let mut held: Vec<Vec<Vec<u8>>> = vec![Vec::new(); self.held.len()];
        let mut left = whole;
        while !left.is_empty() {
            let begun = left;
            let (number, wire) = prost::encoding::decode_key(&mut left).expect("a field");
            let at = self.held.iter().position(|(held, _, _)| *held == number);
            match at {
                Some(at) => {
                    let length = prost::encoding::decode_varint(&mut left).expect("a length");
                    let length = usize::try_from(length).expect("a length that fits");
                    let (record, after) = left.split_at(length);
                    let free = self.held[at].2 == Order::Places
                        && matches!(
                            <proto::Segment as Message>::decode(record).map(|place| place.r#use),
                            Ok(Some(proto::segment::Use::Free(_)))
                        );
                    held[at].push(match free {
                        true => Vec::new(),
                        false => {
                            canonical::canonical_message(&self.shape, &self.held[at].1, record)
                        }
                    });
                    left = after;
                }
                None => {
                    prost::encoding::skip_field(wire, number, &mut left, Default::default())
                        .expect("a field");
                    if number != AGREED_FIELD {
                        rest.extend_from_slice(&begun[..begun.len() - left.len()]);
                    }
                }
            }
        }
        let mut out = canonical::canonical(&self.shape, &Raw(rest));
        for ((number, _, order), mut records) in self.held.iter().zip(held) {
            match order {
                Order::Places => {
                    records.retain(|record| !record.is_empty());
                    records.sort();
                }
                Order::Free => records.sort(),
                Order::Beside => continue,
                Order::Standing => {}
            }
            out.extend_from_slice(&number.to_be_bytes());
            for record in records {
                out.extend_from_slice(&(record.len() as u64).to_be_bytes());
                out.extend_from_slice(&record);
            }
        }
        out
    }

    fn outcome(&self, outcome: &Outcome) -> Vec<u8> {
        let mut out = Vec::new();
        match outcome {
            Outcome::Done(answer) => {
                out.extend_from_slice(b"done");
                out.extend_from_slice(answer.type_name.as_bytes());
                out.extend(canonical::canonical_message(
                    &self.shape,
                    &answer.type_name,
                    &answer.bytes,
                ));
            }
            Outcome::Refused(refusal) => {
                let detail = match refusal.detail_type.as_str() {
                    "virtax.cluster.CannotFollow" => proto::CannotFollow {
                        agreed: 0,
                        ..proto::CannotFollow::decode(refusal.detail.as_slice())
                            .expect("a CannotFollow reads")
                    }
                    .encode_to_vec(),
                    _ => refusal.detail.clone(),
                };
                out.extend_from_slice(b"refused");
                out.extend_from_slice(refusal.reason.as_bytes());
                out.extend_from_slice(refusal.detail_type.as_bytes());
                out.extend(canonical::canonical_message(
                    &self.shape,
                    &refusal.detail_type,
                    &detail,
                ));
            }
        }
        out
    }
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// After each change of a run: the digests of its outcome and of the state
/// it left, both written out for the comparison.
type Marks = Vec<([u8; 32], [u8; 32], [u8; 32])>;

/// `state` as the comparison reads it: at the fifth rules as it is, below
/// them as the raise would leave it (a copy raised), so that what the
/// raise's steps write anew (the places by runs, a zone's records by key,
/// an address held once, the people of the sessions) is compared as the
/// raise writes it, and a run raised at any step is held to the raise of
/// the run that was not.
fn read_raised(compared: &Compared, state: &State) -> (Vec<u8>, Vec<u8>) {
    let read = |state: &State| {
        (
            compared.state(&adapter::whole(state).encode_to_vec()),
            taken(state),
        )
    };
    match virtax_cluster::rules::fifth(state) {
        true => read(state),
        false => {
            let mut view = state.clone();
            virtax_cluster::rules::fifth::raised(&mut view);
            read(&view)
        }
    }
}

/// `changes` applied from `seed`'s start at the fourth rules, raised to the
/// fifth before change `raised` when given; the marks before the raise are
/// `before`'s (run A's), which the same applies at the same rules give.
fn run(
    compared: &Compared,
    seed: u64,
    changes: &[proto::Change],
    raised: Option<usize>,
    tamper: fn(&mut State),
    before: Option<&Marks>,
) -> (Marks, Vec<u8>) {
    let mut state = adapter::hold_whole(&generator::start(BELOW, seed));
    let mut marks = Vec::with_capacity(changes.len());
    for (at, change) in changes.iter().enumerate() {
        if raised == Some(at) {
            virtax_cluster::rules::fifth::raised(&mut state);
            tamper(&mut state);
        }
        let outcome = adapter::apply(&mut state, change.clone());
        let copied = before
            .filter(|_| raised.is_some_and(|raised| at < raised))
            .and_then(|before| before.get(at));
        match copied {
            Some(mark) => marks.push(*mark),
            None => {
                let (whole, taken) = read_raised(compared, &state);
                marks.push((
                    digest(&compared.outcome(&outcome)),
                    digest(&whole),
                    digest(&taken),
                ));
            }
        }
    }
    if raised == Some(changes.len()) {
        virtax_cluster::rules::fifth::raised(&mut state);
        tamper(&mut state);
    }
    assert_eq!(
        virtax_cluster::rules::fifth(&state),
        raised.is_some(),
        "seed {seed}: the run ends at the rules it was given"
    );
    let (mut last, taken) = read_raised(compared, &state);
    last.extend(taken);
    (marks, last)
}

fn kind(change: &proto::Change) -> String {
    let debug = format!("{:?}", change.change);
    let name = |debug: &str| {
        debug
            .trim_start_matches("Some(")
            .split(['(', ' ', '{'])
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    match &change.change {
        Some(proto::change::Change::Reported(reported)) => {
            format!("Reported::{}", name(&format!("{:?}", reported.reported)))
        }
        _ => name(&debug),
    }
}

/// The steps a seed's log is raised at: before the first change, after the
/// last, and one drawn from the seed in between.
fn raised_at(seed: u64, changes: usize) -> Vec<usize> {
    let mut dice = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    dice ^= dice << 13;
    dice ^= dice >> 7;
    dice ^= dice << 17;
    let drawn = match changes {
        0 | 1 => 0,
        _ => 1 + usize::try_from(dice % (changes as u64 - 1)).expect("fits"),
    };
    let mut at = vec![0, drawn, changes];
    at.dedup();
    at
}

/// Where a raised run first parts from the run at the fourth rules: the
/// change and what differs, or the last state.
#[derive(Debug)]
enum Parted {
    Same,
    At { at: usize, what: &'static str },
    Last,
}

/// `changes` run at the fourth rules throughout (run A) and raised to the
/// fifth before each step of `at` (run B, `tamper` done to it right after
/// the raise): where each run B first parts from run A.
fn two_runs(
    compared: &Compared,
    seed: u64,
    changes: &[proto::Change],
    at: &[usize],
    tamper: fn(&mut State),
) -> Vec<(usize, Parted)> {
    let below = run(compared, seed, changes, None, |_| {}, None);
    at.iter()
        .map(|at| {
            let raised = run(compared, seed, changes, Some(*at), tamper, Some(&below.0));
            (*at, parted(&below, &raised))
        })
        .collect()
}

fn parted(below: &(Marks, Vec<u8>), raised: &(Marks, Vec<u8>)) -> Parted {
    for (at, (one, other)) in below.0.iter().zip(&raised.0).enumerate() {
        if one.0 != other.0 {
            return Parted::At {
                at,
                what: "outcome",
            };
        }
        if one.1 != other.1 {
            return Parted::At { at, what: "state" };
        }
        if one.2 != other.2 {
            return Parted::At {
                at,
                what: "taken order",
            };
        }
    }
    match below.1 == raised.1 {
        true => Parted::Same,
        false => Parted::Last,
    }
}

#[test]
fn every_held_kind_has_its_line_of_how_its_rows_are_compared() {
    let named: Vec<&str> = ORDERS.iter().map(|(name, _)| *name).collect();
    assert_eq!(named, Tables::FIELDS);
    for (name, order) in ORDERS {
        let waits = virtax_cluster::rules::fifth::WAITING
            .iter()
            .any(|waiting| waiting.kind == *name);
        assert_eq!(
            *order == Order::Standing,
            waits,
            "{name}: a kind stands as it was put across the raise exactly while its order waits for a carrier"
        );
    }
}

#[test]
fn a_log_raised_to_the_fifth_rules_at_any_step_gives_what_it_gives_at_the_fourth() {
    let compared = Compared::new();
    let mut differ = Vec::new();
    let mut allowed = vec![0usize; DIFFERING.len()];
    let results: Vec<(u64, usize, Vec<proto::Change>, Parted)> = std::thread::scope(|scope| {
        let compared = &compared;
        let started: Vec<_> = SEEDS
            .iter()
            .map(|seed| {
                scope.spawn(move || {
                    let changes: Vec<proto::Change> =
                        generator::generated(*seed, steps(*seed), ABOVE);
                    two_runs(
                        compared,
                        *seed,
                        &changes,
                        &raised_at(*seed, changes.len()),
                        |_| {},
                    )
                    .into_iter()
                    .map(|(at, parted)| (*seed, at, changes.clone(), parted))
                    .collect::<Vec<_>>()
                })
            })
            .collect();
        started
            .into_iter()
            .flat_map(|run| run.join().expect("a run"))
            .collect()
    });
    for (seed, raised, changes, parted) in &results {
        match parted {
            Parted::Same => {}
            Parted::At { at, what } => {
                let change = kind(&changes[*at]);
                match DIFFERING.iter().position(|line| line.change == change) {
                    Some(line) if at >= raised => allowed[line] += 1,
                    _ => differ.push(format!(
                        "seed {seed}, raised before change {raised}: the {what} first differs at change {at} of {} ({change})",
                        changes.len()
                    )),
                }
            }
            Parted::Last => differ.push(format!(
                "seed {seed}, raised before change {raised}: the last state differs"
            )),
        }
    }
    for (line, times) in DIFFERING.iter().zip(&allowed) {
        println!(
            "virtax-try: differs as listed ({}, {}): {} of {} runs: {}",
            line.change,
            line.by,
            times,
            results.len(),
            line.what
        );
    }
    for line in &differ {
        println!("virtax-try: DIFFERS {line}");
    }
    assert!(differ.is_empty(), "{}", differ.join("\n"));
    let unseen: Vec<&str> = DIFFERING
        .iter()
        .zip(&allowed)
        .filter(|(line, times)| **times == 0 && line.shown_by.is_none())
        .map(|(line, _)| line.change)
        .collect();
    assert!(
        unseen.is_empty(),
        "listed as differing, never seen to and shown by no test: {unseen:?}"
    );
}

/// The comparison is held to seeing a difference: a run B made to differ
/// right after the raise (an account it alone holds) parts from run A at
/// once, wherever it is raised, in the state; and a run B left alone parts
/// nowhere.
#[test]
fn the_two_runs_part_where_the_raised_one_differs() {
    let compared = Compared::new();
    let seed = 1;
    let changes: Vec<proto::Change> = generator::generated(seed, 40, ABOVE);
    let at = [0, 20, changes.len()];
    let differing = two_runs(&compared, seed, &changes, &at, |state| {
        let Ok(_) = state.put::<virtax_cluster::state::Accounts>(proto::AcmeAccount {
            issuer: String::from("https://only.in.run.b"),
            ..Default::default()
        });
    });
    for (raised, parted) in &differing {
        match parted {
            Parted::At { at, what: "state" } if at == raised => {}
            Parted::Last if *raised == changes.len() => {}
            _ => panic!(
                "raised before change {raised}: the comparison does not see run B's own account: {parted:?}"
            ),
        }
    }
    for (raised, parted) in two_runs(&compared, seed, &changes, &at, |_| {}) {
        let listed = match &parted {
            Parted::Same => true,
            Parted::At { at, .. } => {
                *at >= raised
                    && DIFFERING
                        .iter()
                        .any(|line| line.change == kind(&changes[*at]))
            }
            Parted::Last => false,
        };
        assert!(
            listed,
            "raised before change {raised}: run B parts from run A with nothing done to it, where no line allows: {parted:?}"
        );
    }
}
