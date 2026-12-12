//! The eight maps of the agreed state held as tables: read from what prost
//! writes for them and written as prost would, each entry as prost reads a
//! map (a value at its default left out, the last of a key kept), in key
//! order; the carried points found by the hidden point they carry as a scan
//! finds them; and every write noted.

use std::collections::{BTreeMap, HashMap};

use prost::Message;
use prost_reflect::{DescriptorPool, DynamicMessage, MapKey, MessageDescriptor, Value};

use super::State;
use crate::proto;
use crate::state::{
    AskOn, AskedOn, ByHidden, CallOff, CallsOff, Carried, CarriedPoint, ControlApplied,
    ControlApplies, ControlBuild, ControlBuilds, Held, PointOn, PointsOn, Pool, PoolSize,
    PoolSizes, Pools, Rows,
};

fn descriptors() -> DescriptorPool {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = protox::compile(
        ["virtax/cluster/cluster.proto"],
        [here.join("proto"), here.join("../machine/proto")],
    )
    .expect("the protocol compiles");
    DescriptorPool::from_file_descriptor_set(files).expect("its descriptors")
}

fn message(pool: &DescriptorPool, name: &str, value: &impl Message) -> Value {
    let descriptor: MessageDescriptor = pool.get_message_by_name(name).expect("a message");
    Value::Message(
        DynamicMessage::decode(descriptor, value.encode_to_vec().as_slice()).expect("read"),
    )
}

fn strings(entries: &[(&str, &str)]) -> Value {
    Value::Map(
        entries
            .iter()
            .map(|(key, value)| {
                (
                    MapKey::String((*key).into()),
                    Value::String((*value).into()),
                )
            })
            .collect(),
    )
}

/// The agreed state with every map filled, as prost writes it: each map's
/// entries in prost's own order, a key of "" and a message value at its
/// default among them.
fn prost_written(pool: &DescriptorPool) -> Vec<u8> {
    let state = pool
        .get_message_by_name("virtax.cluster.State")
        .expect("the state");
    let mut whole = DynamicMessage::new(state.clone());
    let mut set = |field: &str, value: Value| {
        let field = state.get_field_by_name(field).expect("a map field");
        whole.set_field(&field, value);
    };
    set(
        "control_builds",
        strings(&[("ctl-1", "b2"), ("ctl-0", "b1"), ("", "b0")]),
    );
    set(
        "control_applies",
        Value::Map(HashMap::from([
            (
                MapKey::String("ctl-0".into()),
                message(
                    pool,
                    "virtax.cluster.Applies",
                    &proto::Applies { from: 1, to: 4 },
                ),
            ),
            (
                MapKey::String("ctl-1".into()),
                message(pool, "virtax.cluster.Applies", &proto::Applies::default()),
            ),
        ])),
    );
    set(
        "carried",
        strings(&[("p2", "h1"), ("p1", "h1"), ("p3", "h2")]),
    );
    set("point_on", strings(&[("p1", "w1"), ("p0", "w2")]));
    set(
        "pools",
        Value::Map(HashMap::from([
            (
                MapKey::String("w2".into()),
                message(
                    pool,
                    "virtax.cluster.WorkerPool",
                    &proto::WorkerPool {
                        stretches: vec![proto::PoolStretch {
                            pool: "storage-1".into(),
                            from: 0,
                            to: 1 << 30,
                        }],
                        segment: 64 << 20,
                    },
                ),
            ),
            (
                MapKey::String("w1".into()),
                message(
                    pool,
                    "virtax.cluster.WorkerPool",
                    &proto::WorkerPool::default(),
                ),
            ),
        ])),
    );
    set(
        "pool_sizes",
        Value::Map(HashMap::from([
            (MapKey::String("storage-2".into()), Value::U64(2 << 40)),
            (MapKey::String("storage-1".into()), Value::U64(0)),
        ])),
    );
    set(
        "called_off",
        Value::Map(HashMap::from([(
            MapKey::String("m1".into()),
            message(
                pool,
                "virtax.cluster.CalledOff",
                &proto::CalledOff {
                    times: 2,
                    why: "full".into(),
                    ..Default::default()
                },
            ),
        )])),
    );
    set("asked_on", strings(&[("m2", "w1"), ("m1", "w2")]));
    whole.encode_to_vec()
}

fn keys<K: Held>(state: &State) -> Vec<K::Key> {
    state.table::<K>().in_order().map(K::key).collect()
}

#[test]
fn every_map_is_read_from_prost_s_bytes_in_key_order_with_each_value_as_prost_reads_it() {
    let pool = descriptors();
    let state = State::decode(&prost_written(&pool)).expect("read");
    assert_eq!(keys::<ControlBuilds>(&state), ["", "ctl-0", "ctl-1"]);
    assert_eq!(keys::<Carried>(&state), ["p1", "p2", "p3"]);
    assert_eq!(keys::<PointsOn>(&state), ["p0", "p1"]);
    assert_eq!(keys::<Pools>(&state), ["w1", "w2"]);
    assert_eq!(keys::<PoolSizes>(&state), ["storage-1", "storage-2"]);
    assert_eq!(keys::<CallsOff>(&state), ["m1"]);
    assert_eq!(keys::<AskedOn>(&state), ["m1", "m2"]);
    let applies = state.table::<ControlApplies>();
    assert_eq!(
        applies.get(&"ctl-1".into()),
        Some(&ControlApplied {
            node: "ctl-1".into(),
            applies: None,
        }),
        "a value at its default is left out, as prost writes it"
    );
    assert_eq!(
        *applies.get(&"ctl-1".into()).expect("its row").applies(),
        proto::Applies::default()
    );
    assert_eq!(
        state
            .table::<Pools>()
            .get(&"w1".into())
            .map(|row| row.pool.is_none()),
        Some(true)
    );
    assert_eq!(
        state
            .table::<PoolSizes>()
            .get(&"storage-1".into())
            .map(|row| row.size),
        Some(0)
    );
}

#[test]
fn every_map_is_written_back_as_prost_would_write_it_in_key_order() {
    let pool = descriptors();
    let given = prost_written(&pool);
    let state = State::decode(&given).expect("read");
    let written = state.encode();
    let descriptor = pool
        .get_message_by_name("virtax.cluster.State")
        .expect("the state");
    let theirs = DynamicMessage::decode(descriptor.clone(), given.as_slice()).expect("read");
    let ours = DynamicMessage::decode(descriptor.clone(), written.as_slice()).expect("read");
    assert_eq!(ours, theirs, "the very maps prost wrote");
    let mut by_field: BTreeMap<u32, Vec<Vec<u8>>> = BTreeMap::new();
    let mut left = written.as_slice();
    while !left.is_empty() {
        let (number, wire) = prost::encoding::decode_key(&mut left).expect("a key");
        let start = left;
        prost::encoding::skip_field(wire, number, &mut left, Default::default()).expect("a field");
        by_field
            .entry(number)
            .or_default()
            .push(start[..start.len() - left.len()].to_vec());
    }
    let keys_of = |field: &str| -> Vec<String> {
        let number = descriptor
            .get_field_by_name(field)
            .expect("a field")
            .number();
        by_field[&number]
            .iter()
            .map(|record| {
                let mut entry = record.as_slice();
                let entry = prost::encoding::decode_varint(&mut entry)
                    .map(|_| ControlBuild::decode(entry).expect("an entry"))
                    .expect("its length");
                entry.node
            })
            .collect()
    };
    assert_eq!(keys_of("carried"), ["p1", "p2", "p3"], "in key order");
    assert_eq!(keys_of("asked_on"), ["m1", "m2"]);
    let records = |field: &str| -> Vec<Vec<u8>> {
        let number = descriptor
            .get_field_by_name(field)
            .expect("a field")
            .number();
        let mut records = by_field[&number].clone();
        records.sort();
        records
    };
    let prost_records = |bytes: Vec<u8>| -> Vec<Vec<u8>> {
        let mut records = Vec::new();
        let mut left = bytes.as_slice();
        while !left.is_empty() {
            let (number, wire) = prost::encoding::decode_key(&mut left).expect("a key");
            let start = left;
            prost::encoding::skip_field(wire, number, &mut left, Default::default())
                .expect("a field");
            records.push(start[..start.len() - left.len()].to_vec());
        }
        records.sort();
        records
    };
    let number = |field: &str| {
        descriptor
            .get_field_by_name(field)
            .expect("a field")
            .number()
    };
    let mut theirs = Vec::new();
    prost::encoding::hash_map::encode(
        prost::encoding::string::encode,
        prost::encoding::string::encoded_len,
        prost::encoding::message::encode,
        prost::encoding::message::encoded_len,
        number("control_applies"),
        &HashMap::from([
            (String::from("ctl-0"), proto::Applies { from: 1, to: 4 }),
            (String::from("ctl-1"), proto::Applies::default()),
        ]),
        &mut theirs,
    );
    assert_eq!(
        records("control_applies"),
        prost_records(theirs),
        "each entry as prost writes it, a value at its default left out"
    );
    let mut theirs = Vec::new();
    prost::encoding::hash_map::encode(
        prost::encoding::string::encode,
        prost::encoding::string::encoded_len,
        prost::encoding::uint64::encode,
        prost::encoding::uint64::encoded_len,
        number("pool_sizes"),
        &HashMap::from([
            (String::from("storage-2"), 2u64 << 40),
            (String::from("storage-1"), 0),
        ]),
        &mut theirs,
    );
    assert_eq!(records("pool_sizes"), prost_records(theirs));
    let mut theirs = Vec::new();
    prost::encoding::hash_map::encode(
        prost::encoding::string::encode,
        prost::encoding::string::encoded_len,
        prost::encoding::string::encode,
        prost::encoding::string::encoded_len,
        number("control_builds"),
        &HashMap::from([
            (String::from("ctl-1"), String::from("b2")),
            (String::from("ctl-0"), String::from("b1")),
            (String::new(), String::from("b0")),
        ]),
        &mut theirs,
    );
    assert_eq!(
        records("control_builds"),
        prost_records(theirs),
        "an entry with no key written without one"
    );
}

#[test]
fn of_two_entries_of_one_key_the_later_is_kept_as_prost_keeps_it() {
    let pool = descriptors();
    let number = |field: &str| {
        pool.get_message_by_name("virtax.cluster.State")
            .and_then(|state| state.get_field_by_name(field))
            .expect("a map field")
            .number()
    };
    let mut bytes = Vec::new();
    for (point, hidden) in [("p1", "first"), ("p0", "other"), ("p1", "last")] {
        prost::encoding::message::encode(
            number("carried"),
            &CarriedPoint::new(point.into(), hidden.into()),
            &mut bytes,
        );
    }
    for size in [7, 9] {
        prost::encoding::message::encode(
            number("pool_sizes"),
            &PoolSize::new("storage-1".into(), size),
            &mut bytes,
        );
    }
    let state = State::decode(&bytes).expect("read");
    let carried: Vec<(String, String)> = state
        .table::<Carried>()
        .in_order()
        .map(|row| (row.point.clone(), row.hidden.clone()))
        .collect();
    assert_eq!(
        carried,
        [("p0".into(), "other".into()), ("p1".into(), "last".into())]
    );
    assert_eq!(
        state
            .table::<PoolSizes>()
            .get(&"storage-1".into())
            .map(|row| row.size),
        Some(9)
    );
    let theirs = DynamicMessage::decode(
        pool.get_message_by_name("virtax.cluster.State")
            .expect("the state"),
        bytes.as_slice(),
    )
    .expect("read");
    let ours = DynamicMessage::decode(
        pool.get_message_by_name("virtax.cluster.State")
            .expect("the state"),
        state.encode().as_slice(),
    )
    .expect("read");
    assert_eq!(ours, theirs, "prost keeps the later too");
}

#[test]
fn a_value_at_its_default_is_kept_as_none_whether_made_or_read() {
    assert_eq!(
        ControlApplied::new("c".into(), proto::Applies::default()).applies,
        None
    );
    assert_eq!(
        Pool::new("w".into(), proto::WorkerPool::default()).pool,
        None
    );
    assert_eq!(
        CallOff::new("m".into(), proto::CalledOff::default()).off,
        None
    );
    let written = ControlApplied {
        node: "c".into(),
        applies: Some(proto::Applies::default()),
    }
    .encode_to_vec();
    let mut bytes = Vec::new();
    let number = proto::STATE_FIELDS
        .iter()
        .find(|(name, _)| *name == "control_applies")
        .map(|(_, number)| *number)
        .expect("the field");
    prost::encoding::bytes::encode(number, &written, &mut bytes);
    let state = State::decode(&bytes).expect("read");
    assert_eq!(
        state
            .table::<ControlApplies>()
            .get(&"c".into())
            .map(|row| row.applies),
        Some(None),
        "Some(default) read from bytes is kept as None"
    );
    let mut ours = Vec::new();
    prost::encoding::message::encode(
        number,
        &ControlApplied {
            node: "c".into(),
            applies: None,
        },
        &mut ours,
    );
    assert_eq!(state.encode(), ours, "and written without its value");
}

#[test]
fn a_map_s_rows_stand_in_key_order_whatever_order_they_are_put_in() {
    let mut state = State::from(proto::State::default());
    for worker in ["w3", "w1", "w2"] {
        let Ok(_) = state.put::<AskedOn>(AskOn::new(format!("m-{worker}"), worker.into()));
    }
    state.delete::<AskedOn>(&"m-w1".into());
    let Ok(_) = state.put::<AskedOn>(AskOn::new("m-w1".into(), "w1".into()));
    assert_eq!(keys::<AskedOn>(&state), ["m-w1", "m-w2", "m-w3"]);
    let again = State::decode(&state.encode()).expect("read");
    assert_eq!(keys::<AskedOn>(&again), ["m-w1", "m-w2", "m-w3"]);
}

#[test]
fn the_points_carrying_a_hidden_point_are_what_a_scan_finds_after_every_write() {
    let mut state = State::from(proto::State::default());
    let mut dice = 0x9e37_79b9_7f4a_7c15u64;
    let mut roll = |sides: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % sides
    };
    for step in 0..2_000 {
        let point = format!("p{}", roll(40));
        match roll(4) {
            0 => {
                state.delete::<Carried>(&point);
            }
            _ => {
                let Ok(_) = state.put::<Carried>(CarriedPoint::new(point, format!("h{}", roll(6))));
            }
        }
        for hidden in (0..6).map(|n| format!("h{n}")) {
            let found: Vec<&str> = state
                .table::<Carried>()
                .on::<ByHidden>(&hidden)
                .map(|row| row.point.as_str())
                .collect();
            let mut scanned: Vec<&str> = state
                .table::<Carried>()
                .in_order()
                .filter(|row| row.hidden == hidden)
                .map(|row| row.point.as_str())
                .collect();
            scanned.sort_unstable();
            assert_eq!(found, scanned, "step {step}, hidden {hidden}");
        }
    }
}

/// A write of `row`, then the key's delete, each noted touched under its
/// kind with its row before and after.
fn noted<K: Held>(row: K::Row) {
    let mut state = State::from(proto::State::default());
    let _ = state.take_touched();
    let key = K::key(&row);
    assert!(state.put::<K>(row.clone()).is_ok());
    let touched = state.take_touched();
    assert_eq!(touched.kinds().collect::<Vec<_>>(), [K::FIELD]);
    let Some(Rows::Changed(changed)) = touched.of::<K>() else {
        panic!("{}: the put is not noted", K::FIELD);
    };
    let wrote = changed.get(&key).expect("the key noted");
    assert_eq!(wrote.before, None);
    assert_eq!(wrote.after.as_ref().map(|placed| &placed.row), Some(&row));
    state.delete::<K>(&key);
    let touched = state.take_touched();
    let Some(Rows::Changed(changed)) = touched.of::<K>() else {
        panic!("{}: the delete is not noted", K::FIELD);
    };
    let wrote = changed.get(&key).expect("the key noted");
    assert_eq!(wrote.before.as_ref().map(|placed| &placed.row), Some(&row));
    assert_eq!(wrote.after, None);
}

#[test]
fn every_write_of_every_map_is_noted_under_its_kind() {
    noted::<ControlBuilds>(ControlBuild::new("c".into(), "b".into()));
    noted::<ControlApplies>(ControlApplied::new(
        "c".into(),
        proto::Applies { from: 1, to: 4 },
    ));
    noted::<Carried>(CarriedPoint::new("p".into(), "h".into()));
    noted::<PointsOn>(PointOn::new("p".into(), "w".into()));
    noted::<Pools>(Pool::new(
        "w".into(),
        proto::WorkerPool {
            segment: 1,
            ..Default::default()
        },
    ));
    noted::<PoolSizes>(PoolSize::new("v".into(), 1));
    noted::<CallsOff>(CallOff::new(
        "m".into(),
        proto::CalledOff {
            times: 1,
            ..Default::default()
        },
    ));
    noted::<AskedOn>(AskOn::new("m".into(), "w".into()));
}

#[test]
fn the_highest_segment_a_pool_says_is_the_largest_of_a_scan_after_every_write() {
    use crate::state::{BySegment, Pool, Pools};
    let mut state = State::from(proto::State::default());
    let mut dice = 0x9e37_79b9_7f4a_7c15_u64;
    for step in 0..2_000 {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        let node = format!("w{}", dice % 12);
        match (dice >> 8) % 4 {
            0 => {
                let _ = state.delete::<Pools>(&node);
            }
            _ => {
                let Ok(_) = state.put::<Pools>(Pool::new(
                    node,
                    proto::WorkerPool {
                        segment: (dice >> 16) % 5 * 64,
                        ..proto::WorkerPool::default()
                    },
                ));
            }
        }
        let scanned = state
            .table::<Pools>()
            .in_order()
            .map(|row| row.pool().segment)
            .max()
            .filter(|segment| *segment != 0);
        assert_eq!(
            state.table::<Pools>().highest::<BySegment>().copied(),
            scanned,
            "step {step}"
        );
    }
}
