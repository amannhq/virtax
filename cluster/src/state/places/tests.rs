use prost::Message;

use super::{Firsts, GRID, Places};
use crate::proto;
use crate::proto::segment::Use;
use crate::state::{Placed, PoolPlaces, Registered, Rows, State, Wrote};

fn held(by: &str, layer: &str) -> Option<Use> {
    Some(Use::Held(proto::segment::Held {
        by: String::from(by),
        layer: Some(proto::StoredLayerName {
            name: Some(proto::stored_layer_name::Name::Disk(String::from(layer))),
        }),
        incarnation: 1,
        sequence: 2,
    }))
}

fn free() -> Option<Use> {
    Some(Use::Free(proto::segment::Free {}))
}

fn place(on: &str, at: u64, r#use: Option<Use>) -> proto::Segment {
    proto::Segment {
        on: String::from(on),
        at,
        r#use,
    }
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below.max(1)
    }
}

/// Places drawn from few, on the grid and off it, and far beyond any pool.
fn drawn(dice: &mut Dice) -> (String, u64) {
    let on = format!("storage-{}", dice.roll(3));
    let at = match dice.roll(6) {
        0 => GRID * dice.roll(8) + 4096,
        1 => (1 << 50) + GRID * dice.roll(3),
        2 => u64::MAX - dice.roll(2),
        3 => GRID * (1_024 * dice.roll(4) + dice.roll(3)),
        _ => GRID * dice.roll(40),
    };
    (on, at)
}

/// The place at `position` given the use `r#use`, as the state's write of
/// it does.
fn set_use(places: &mut Places, position: u64, r#use: Option<Use>) {
    if let Some(mut row) = places.get(position).cloned() {
        row.r#use = r#use;
        places.set(position, row);
    }
}

fn first_by_scan(places: &Places, on: &str, at: u64) -> Option<u64> {
    places
        .positioned()
        .find(|(_, row)| row.on == on && row.at == at)
        .map(|(position, _)| position)
}

#[test]
fn where_a_place_is_first_listed_is_what_a_scan_finds_after_every_write() {
    for seed in 1..=16_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
        let mut places = Places::default();
        let mut asked = Vec::new();
        for step in 0..400 {
            let (on, at) = drawn(&mut dice);
            asked.push((on.clone(), at));
            match dice.roll(3) {
                0 if places.listed() > 0 => {
                    let position = dice.roll(places.listed());
                    set_use(&mut places, position, held("w1", &format!("l{step}")));
                }
                _ => {
                    places.push(place(&on, at, free()));
                }
            }
            for (on, at) in &asked {
                assert_eq!(
                    places.first(on, *at).map(|(position, _)| position),
                    first_by_scan(&places, on, *at),
                    "seed {seed} step {step}: {on} at {at}"
                );
            }
        }
    }
}

#[test]
fn a_place_listed_twice_is_found_where_it_is_first_listed_and_a_write_does_not_move_it() {
    let mut places: Places = [
        place("storage-1", 3 * GRID, free()),
        place("storage-1", 3 * GRID, held("w1", "d0-live")),
        place("storage-2", 5 * GRID + 4096, held("w2", "d1-live")),
        place("storage-2", 5 * GRID + 4096, free()),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        places.first("storage-1", 3 * GRID).map(|(at, _)| at),
        Some(0)
    );
    assert_eq!(
        places.first("storage-2", 5 * GRID + 4096).map(|(at, _)| at),
        Some(2)
    );
    set_use(&mut places, 0, held("w3", "d9-live"));
    set_use(&mut places, 1, free());
    assert_eq!(
        places.first("storage-1", 3 * GRID).map(|(at, _)| at),
        Some(0)
    );
    places.push(place("storage-1", 3 * GRID, free()));
    assert_eq!(
        places.first("storage-1", 3 * GRID).map(|(at, _)| at),
        Some(0)
    );
    assert_eq!(
        places.first("storage-3", 3 * GRID),
        None,
        "a volume never seen"
    );
}

#[test]
fn a_position_no_slot_holds_is_kept_beside_the_grid() {
    let mut firsts = Firsts::default();
    let beyond = [
        ("storage-1", 7 * GRID, u64::from(u32::MAX) - 1),
        ("storage-1", 8 * GRID, u64::from(u32::MAX)),
        ("storage-1", 9 * GRID, u64::MAX),
        ("storage-2", 7 * GRID + 1, 5),
        ("storage-3", u64::MAX, 6),
    ];
    for (on, at, position) in beyond {
        firsts.note(on, at, position);
    }
    for (on, at, position) in beyond {
        assert_eq!(firsts.first(on, at), Some(position), "{on} at {at}");
    }
    firsts.note("storage-1", 9 * GRID, 1);
    assert_eq!(
        firsts.first("storage-1", 9 * GRID),
        Some(u64::MAX),
        "the first stays the first"
    );
    assert_eq!(firsts.first("storage-1", 10 * GRID), None);
}

/// What prost writes for the agreed state with every field: written through
/// the protocol's own descriptors, the places set as its segments.
fn prost_whole(rest: &proto::State, places: &[proto::Segment]) -> Vec<u8> {
    use prost_reflect::{DescriptorPool, DynamicMessage, Value};
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = protox::compile(
        ["virtax/cluster/cluster.proto"],
        [here.join("proto"), here.join("../machine/proto")],
    )
    .expect("the protocol compiles");
    let pool = DescriptorPool::from_file_descriptor_set(files).expect("its descriptors");
    let state = pool
        .get_message_by_name("virtax.cluster.State")
        .expect("the state");
    let segment = pool
        .get_message_by_name("virtax.cluster.Segment")
        .expect("a place");
    let mut whole =
        DynamicMessage::decode(state.clone(), rest.encode_to_vec().as_slice()).expect("read");
    let field = state
        .get_field_by_name("segments")
        .expect("the segments field");
    whole.set_field(
        &field,
        Value::List(
            places
                .iter()
                .map(|row| {
                    Value::Message(
                        DynamicMessage::decode(segment.clone(), row.encode_to_vec().as_slice())
                            .expect("read"),
                    )
                })
                .collect(),
        ),
    );
    whole.encode_to_vec()
}

fn around() -> proto::State {
    proto::State {
        rules: 4,
        image_names: 3,
        layers: vec![proto::StoredLayer {
            layer: Some(proto::StoredLayerName {
                name: Some(proto::stored_layer_name::Name::Disk(String::from(
                    "d0-live",
                ))),
            }),
            whole: true,
            here: vec![String::from("w1")],
        }],
        pool_sizes: [(String::from("storage-1"), 1 << 40)].into_iter().collect(),
        ..Default::default()
    }
}

fn some_places(count: u64) -> Vec<proto::Segment> {
    (0..count)
        .map(|n| {
            place(
                if n % 2 == 0 { "storage-1" } else { "storage-2" },
                (n / 2) * GRID + if n % 11 == 0 { 4096 } else { 0 },
                match n % 3 {
                    0 => free(),
                    1 => held("w1", &format!("d{}", n % 5)),
                    _ => Some(Use::Sealed(proto::segment::Sealed {
                        layer: Some(proto::StoredLayerName {
                            name: Some(proto::stored_layer_name::Name::Memory(format!("m{n}"))),
                        }),
                    })),
                },
            )
        })
        .collect()
}

#[test]
fn a_state_with_places_is_written_byte_for_byte_as_prost_writes_it_and_reads_back() {
    for count in [0, 1, 64, 65, 500] {
        let mut rows = some_places(count);
        if count > 3 {
            rows.push(rows[1].clone());
        }
        let state = State::from_ordered(around(), rows.clone());
        let kept = state.encode();
        assert_eq!(kept, prost_whole(&around(), &rows), "{count} places");
        assert_eq!(kept.len(), state.encoded_len());
        let again = State::decode(&kept).expect("read");
        assert!(again == state, "{count} places read back");
        assert!(again.segments().iter().eq(rows.iter()));
    }
}

#[test]
fn every_write_of_a_place_is_noted_with_its_position_and_a_state_taken_in_is_whole() {
    let kept = State::from_ordered(around(), some_places(10)).encode();
    let mut state = State::decode(&kept).expect("read");
    assert_eq!(state.take_touched().of::<PoolPlaces>(), Some(&Rows::Whole));
    let before = state.segments().get(4).cloned();
    state.use_place(4, held("w9", "d4"));
    let added = place("storage-3", GRID, held("w9", "d4"));
    let position = state.list_place(added.clone());
    assert_eq!(position, 10);
    let touched = state.take_touched();
    let Some(Rows::Changed(changed)) = touched.of::<PoolPlaces>() else {
        panic!("the places were written: {touched:?}");
    };
    let expected = [
        (
            4,
            Wrote {
                before: before.map(|row| Placed { at: 4, row }),
                after: state
                    .segments()
                    .get(4)
                    .cloned()
                    .map(|row| Placed { at: 4, row }),
            },
        ),
        (
            10,
            Wrote {
                before: None,
                after: Some(Placed { at: 10, row: added }),
            },
        ),
    ];
    assert_eq!(changed.clone(), expected.into_iter().collect());
    let as_it_was = state.segments().get(2).and_then(|row| row.r#use.clone());
    state.use_place(2, held("w1", "d7"));
    state.use_place(2, as_it_was);
    assert_eq!(
        state.take_touched().of::<PoolPlaces>(),
        None,
        "a place written back as it was"
    );
    state.use_place(99, free());
    assert_eq!(
        state.take_touched().of::<PoolPlaces>(),
        None,
        "no place at that position"
    );
}

#[test]
fn a_copy_of_the_state_shares_its_places_until_one_writes() {
    let state = State::from_ordered(around(), some_places(300));
    let mut copy = state.clone();
    let shares = |one: &State, two: &State, at: u64| {
        PoolPlaces::holding(&one.tables).shares(PoolPlaces::holding(&two.tables), at)
    };
    assert!((0..300).all(|at| shares(&state, &copy, at)));
    copy.use_place(130, free());
    assert!(!shares(&state, &copy, 130));
    assert!(shares(&state, &copy, 0) && shares(&state, &copy, 299));
    assert_ne!(
        state.segments().get(130),
        copy.segments().get(130),
        "the original keeps its place"
    );
}

type Scanned = (
    Vec<(super::LayerKey, Vec<u64>)>,
    Vec<((String, Option<super::LayerKey>), Vec<u64>)>,
);

/// The places' indexes as a scan of every place works them out.
fn scanned(places: &Places) -> Scanned {
    let mut by_layer = std::collections::BTreeMap::<super::LayerKey, Vec<u64>>::new();
    let mut by_holder =
        std::collections::BTreeMap::<(String, Option<super::LayerKey>), Vec<u64>>::new();
    for (position, place) in places.positioned() {
        match &place.r#use {
            Some(Use::Held(held)) => {
                let layer = held.layer.as_ref().map(super::LayerKey::of);
                if let Some(layer) = layer.clone() {
                    by_layer.entry(layer).or_default().push(position);
                }
                by_holder
                    .entry((held.by.clone(), layer))
                    .or_default()
                    .push(position);
            }
            Some(Use::Sealed(sealed)) => {
                if let Some(layer) = sealed.layer.as_ref() {
                    by_layer
                        .entry(super::LayerKey::of(layer))
                        .or_default()
                        .push(position);
                }
            }
            Some(Use::Free(_)) | None => {}
        }
    }
    (
        by_layer.into_iter().collect(),
        by_holder.into_iter().collect(),
    )
}

fn drawn_use(dice: &mut Dice) -> Option<Use> {
    let layer = |dice: &mut Dice| match dice.roll(5) {
        0 => None,
        1 => Some(proto::StoredLayerName { name: None }),
        2 => Some(proto::StoredLayerName {
            name: Some(proto::stored_layer_name::Name::Memory(format!(
                "m{}",
                dice.roll(3)
            ))),
        }),
        3 => Some(proto::StoredLayerName {
            name: Some(proto::stored_layer_name::Name::State(format!(
                "p{}",
                dice.roll(3)
            ))),
        }),
        _ => Some(proto::StoredLayerName {
            name: Some(proto::stored_layer_name::Name::Disk(format!(
                "d{}",
                dice.roll(4)
            ))),
        }),
    };
    match dice.roll(5) {
        0 => None,
        1 => free(),
        2 => Some(Use::Sealed(proto::segment::Sealed { layer: layer(dice) })),
        _ => Some(Use::Held(proto::segment::Held {
            by: format!("w{}", dice.roll(3)),
            layer: layer(dice),
            incarnation: dice.roll(3),
            sequence: dice.roll(9),
        })),
    }
}

#[test]
fn the_places_indexes_agree_with_a_scan_after_every_write_and_in_every_copy() {
    for seed in 1..=16_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let rows: Vec<proto::Segment> = (0..dice.roll(80))
            .map(|n| {
                let r#use = drawn_use(&mut dice);
                place("storage-1", n * GRID, r#use)
            })
            .collect();
        let mut places: Places = rows.into_iter().collect();
        let mut copies = Vec::new();
        for step in 0..300 {
            match dice.roll(4) {
                0 => {
                    let at = dice.roll(200) * GRID;
                    let r#use = drawn_use(&mut dice);
                    places.push(place("storage-2", at, r#use));
                }
                1 => copies.push((places.clone(), scanned(&places))),
                _ if places.listed() > 0 => {
                    let position = dice.roll(places.listed());
                    let r#use = drawn_use(&mut dice);
                    set_use(&mut places, position, r#use);
                }
                _ => {}
            }
            let (by_layer, by_holder) = scanned(&places);
            assert_eq!(
                places.entries::<super::ByLayer>(),
                by_layer,
                "seed {seed} step {step}"
            );
            assert_eq!(
                places.entries::<super::ByHolder>(),
                by_holder,
                "seed {seed} step {step}"
            );
        }
        for (copy, (by_layer, by_holder)) in copies {
            assert_eq!(copy.entries::<super::ByLayer>(), by_layer);
            assert_eq!(copy.entries::<super::ByHolder>(), by_holder);
        }
    }
}

#[test]
fn what_the_places_feed_is_what_their_rows_make_after_every_write() {
    use crate::state::derived::Taken;
    use crate::state::tests::derived::fed_by_writes_is_built_again;
    let layer = |n: u64| proto::StoredLayerName {
        name: Some(proto::stored_layer_name::Name::Disk(format!("d{n}"))),
    };
    fed_by_writes_is_built_again(
        2_000,
        |state, dice| {
            let on = format!("storage-{}", dice.roll(2));
            let at = dice.roll(30) * GRID + if dice.roll(9) == 0 { 4096 } else { 0 };
            let by = format!("w{}", dice.roll(2));
            let named = layer(dice.roll(4));
            match dice.roll(5) {
                0 | 1 => state.hold(
                    &on,
                    at,
                    &held(&by, &format!("d{}", dice.roll(4))).expect("held"),
                ),
                2 => state.give_back(&by, Some(&named), &[proto::SegmentAt { on, at }]),
                3 => state.seal_layer(&named),
                _ => state.free_layer(&named, dice.roll(2) == 0),
            }
        },
        |state| {
            let mut wanted = crate::state::Derived::default();
            for place in state.segments().iter() {
                wanted.pool_volumes.add(place.on.clone());
                let taken = match place.r#use {
                    Some(Use::Held(_)) => Some(Taken::Held),
                    Some(Use::Sealed(_)) => Some(Taken::Sealed),
                    Some(Use::Free(_)) | None => None,
                };
                if let Some(taken) = taken {
                    wanted.pool_uses.add((place.on.clone(), taken));
                    wanted
                        .pool_chunks
                        .add((place.on.clone(), place.at / super::CHUNK));
                }
            }
            wanted
        },
    );
}
