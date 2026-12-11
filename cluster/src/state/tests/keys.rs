use std::any::TypeId;
use std::fmt::Debug;

use prost::Message;

use super::super::keys::{
    KEPT, KEPT_KEYS, Kept, KeyBytes, KeyUnread, from_key_bytes, from_record, key_bytes, record,
};
use super::super::{Accounts, State, Tables};
use super::account;
use super::holdings::Numbered;
use crate::proto;

#[derive(Clone)]
pub(super) struct Seeded(pub(super) u64);

impl Seeded {
    pub(super) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(super) fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    pub(super) fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[usize::try_from(self.below(from.len() as u64)).expect("a small index")]
    }
}

trait Drawn: Sized {
    fn drawn(seeded: &mut Seeded) -> Self;
}

impl Drawn for u64 {
    fn drawn(seeded: &mut Seeded) -> Self {
        match seeded.below(4) {
            0 => seeded.pick(&[0, 1, 0xFF, 0x100, u64::MAX, u64::MAX - 1, 1 << 63]),
            1 => seeded.below(300),
            _ => seeded.next(),
        }
    }
}

impl Drawn for Vec<u8> {
    fn drawn(seeded: &mut Seeded) -> Self {
        let length = seeded.pick(&[0, 0, 1, 1, 2, 3, 5, 8, 17]);
        (0..length)
            .map(|_| match seeded.below(3) {
                0 => seeded.pick(&[0x00, 0x00, 0xFF, 0x01, 0xFE]),
                _ => u8::try_from(seeded.below(256)).expect("a byte"),
            })
            .collect()
    }
}

impl Drawn for String {
    fn drawn(seeded: &mut Seeded) -> Self {
        let length = seeded.pick(&[0, 0, 1, 1, 2, 3, 5, 8]);
        (0..length)
            .map(|_| {
                seeded.pick(&[
                    '\0', '\0', 'a', 'b', '\u{1}', '\u{7f}', 'é', '\u{ffff}', '😀',
                ])
            })
            .collect()
    }
}

impl<A: Drawn, B: Drawn> Drawn for (A, B) {
    fn drawn(seeded: &mut Seeded) -> Self {
        (A::drawn(seeded), B::drawn(seeded))
    }
}

impl<A: Drawn, B: Drawn, C: Drawn> Drawn for (A, B, C) {
    fn drawn(seeded: &mut Seeded) -> Self {
        (A::drawn(seeded), B::drawn(seeded), C::drawn(seeded))
    }
}

const SEEDS: [u64; 4] = [1, 2, 3, 4];
const KEYS: usize = 400;

/// Over keys drawn from `seed`, many of them alike: the bytes of two keys
/// sort as the keys do, each key reads back from its bytes alone, and a key
/// read from bytes with more after it leaves exactly that.
fn holds_the_format<K: KeyBytes + Drawn + Debug + Clone>(seed: u64) {
    let mut seeded = Seeded(seed);
    let keys: Vec<K> = (0..KEYS).map(|_| K::drawn(&mut seeded)).collect();
    for key in &keys {
        let bytes = key_bytes(key);
        assert_eq!(from_key_bytes::<K>(&bytes).as_ref(), Ok(key), "{key:?}");
        let mut followed = bytes.clone();
        followed.extend_from_slice(&[0x00, 0x01, 0xFF]);
        let mut left = followed.as_slice();
        assert_eq!(K::read_key(&mut left).as_ref(), Ok(key), "{key:?}");
        assert_eq!(left, &[0x00, 0x01, 0xFF], "{key:?}");
        assert_eq!(
            from_key_bytes::<K>(&followed),
            Err(KeyUnread::Trailing { left: 3 }),
            "{key:?}"
        );
    }
    for one in &keys {
        for other in &keys {
            assert_eq!(
                key_bytes(one).cmp(&key_bytes(other)),
                one.cmp(other),
                "{one:?} and {other:?}"
            );
        }
    }
}

/// Over byte strings drawn from `seed`, most of them near keys: each is
/// refused in words, or is a key whose bytes are exactly the string. No byte
/// string a store could hold makes a reader panic.
fn refuses_what_it_did_not_write<K: KeyBytes + Debug>(seed: u64) {
    let mut seeded = Seeded(seed);
    for _ in 0..4 * KEYS {
        let length = seeded.below(24);
        let bytes: Vec<u8> = (0..length)
            .map(|_| match seeded.below(2) {
                0 => seeded.pick(&[0x00, 0x00, 0x00, 0xFF, 0x01, 0xFE, 0x61]),
                _ => u8::try_from(seeded.below(256)).expect("a byte"),
            })
            .collect();
        if let Ok(key) = from_key_bytes::<K>(&bytes) {
            assert_eq!(key_bytes(&key), bytes, "{key:?} read from other bytes");
        }
    }
}

type Holds = (fn() -> TypeId, fn(u64), fn(u64));

/// Every type a kind's key is, with the property test that holds it.
const COVERED: &[Holds] = &[
    (
        TypeId::of::<u64>,
        holds_the_format::<u64>,
        refuses_what_it_did_not_write::<u64>,
    ),
    (
        TypeId::of::<String>,
        holds_the_format::<String>,
        refuses_what_it_did_not_write::<String>,
    ),
    (
        TypeId::of::<Vec<u8>>,
        holds_the_format::<Vec<u8>>,
        refuses_what_it_did_not_write::<Vec<u8>>,
    ),
    (
        TypeId::of::<(String, u64)>,
        holds_the_format::<(String, u64)>,
        refuses_what_it_did_not_write::<(String, u64)>,
    ),
    (
        TypeId::of::<(String, String)>,
        holds_the_format::<(String, String)>,
        refuses_what_it_did_not_write::<(String, String)>,
    ),
    (
        TypeId::of::<(u64, String)>,
        holds_the_format::<(u64, String)>,
        refuses_what_it_did_not_write::<(u64, String)>,
    ),
    (
        TypeId::of::<(Vec<u8>, u64, String)>,
        holds_the_format::<(Vec<u8>, u64, String)>,
        refuses_what_it_did_not_write::<(Vec<u8>, u64, String)>,
    ),
];

#[test]
fn every_kept_kinds_key_sorts_as_its_bytes_and_reads_back() {
    for (field, key, name) in KEPT_KEYS {
        let Some((_, holds, refuses)) = COVERED.iter().find(|(covered, _, _)| covered() == key())
        else {
            panic!(
                "the key of {field} ({}) has no property test: add its type to COVERED",
                name()
            );
        };
        for seed in SEEDS {
            holds(seed);
            refuses(seed);
        }
    }
}

#[test]
fn every_covered_key_type_sorts_as_its_bytes_and_reads_back() {
    for (_, holds, refuses) in COVERED {
        for seed in SEEDS {
            holds(seed);
            refuses(seed);
        }
    }
}

/// The bytes a kind kept row by row keeps a key under.
fn kept_under<K: Kept>(key: &K::Key) -> Vec<u8> {
    key_bytes(key)
}

#[test]
fn the_keys_bytes_are_the_format() {
    assert_eq!(
        kept_under::<Accounts>(&String::from("a\0")),
        [0x61, 0x00, 0xFF, 0x00, 0x00]
    );
    assert_eq!(kept_under::<Numbered>(&7), [0, 0, 0, 0, 0, 0, 0, 7]);
    assert_eq!(key_bytes(&0u64), [0; 8]);
    assert_eq!(key_bytes(&1u64), [0, 0, 0, 0, 0, 0, 0, 1]);
    assert_eq!(
        key_bytes(&0x0102_0304_0506_0708u64),
        [1, 2, 3, 4, 5, 6, 7, 8]
    );
    assert_eq!(key_bytes(&u64::MAX), [0xFF; 8]);
    assert_eq!(key_bytes(&String::new()), [0x00, 0x00]);
    assert_eq!(key_bytes(&String::from("ab")), [0x61, 0x62, 0x00, 0x00]);
    assert_eq!(
        key_bytes(&String::from("a\0b")),
        [0x61, 0x00, 0xFF, 0x62, 0x00, 0x00]
    );
    assert_eq!(key_bytes(&String::from("\0")), [0x00, 0xFF, 0x00, 0x00]);
    assert_eq!(key_bytes(&String::from("é")), [0xC3, 0xA9, 0x00, 0x00]);
    assert_eq!(key_bytes(&Vec::<u8>::new()), [0x00, 0x00]);
    assert_eq!(
        key_bytes(&vec![0xFFu8, 0x00, 0x00, 0x01]),
        [0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x01, 0x00, 0x00]
    );
    assert_eq!(
        key_bytes(&(String::from("m"), 2u64)),
        [0x6D, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 2]
    );
    assert_eq!(
        key_bytes(&(3u64, String::new(), String::from("z"))),
        [0, 0, 0, 0, 0, 0, 0, 3, 0x00, 0x00, 0x7A, 0x00, 0x00]
    );
}

#[test]
fn bytes_that_are_no_key_are_refused_in_words() {
    assert_eq!(
        from_key_bytes::<u64>(&[1, 2, 3]),
        Err(KeyUnread::Short { left: 3 })
    );
    assert_eq!(
        from_key_bytes::<u64>(&[]),
        Err(KeyUnread::Short { left: 0 })
    );
    assert_eq!(
        from_key_bytes::<u64>(&[0; 9]),
        Err(KeyUnread::Trailing { left: 1 })
    );
    assert_eq!(from_key_bytes::<String>(&[]), Err(KeyUnread::Unended));
    assert_eq!(from_key_bytes::<String>(&[0x61]), Err(KeyUnread::Unended));
    assert_eq!(
        from_key_bytes::<String>(&[0x61, 0x00]),
        Err(KeyUnread::Unended)
    );
    assert_eq!(
        from_key_bytes::<String>(&[0x61, 0x00, 0x01, 0x00, 0x00]),
        Err(KeyUnread::Escape { after: 0x01 })
    );
    assert_eq!(
        from_key_bytes::<Vec<u8>>(&[0x00, 0xFE]),
        Err(KeyUnread::Escape { after: 0xFE })
    );
    assert_eq!(
        from_key_bytes::<String>(&[0xFF, 0x00, 0x00]),
        Err(KeyUnread::NotUtf8)
    );
    assert_eq!(
        from_key_bytes::<Vec<u8>>(&[0xFF, 0x00, 0x00]),
        Ok(vec![0xFF])
    );
    assert_eq!(
        from_key_bytes::<(String, u64)>(&[0x00, 0x00, 1]),
        Err(KeyUnread::Short { left: 1 })
    );
    assert_eq!(
        from_key_bytes::<String>(&[0x00, 0x00, 0x00, 0x00]),
        Err(KeyUnread::Trailing { left: 2 })
    );
    for error in [
        KeyUnread::Short { left: 3 },
        KeyUnread::Unended,
        KeyUnread::Escape { after: 1 },
        KeyUnread::NotUtf8,
        KeyUnread::Trailing { left: 2 },
    ] {
        assert!(!error.to_string().is_empty());
    }
}

/// The record of a row is the very bytes the whole agreed state holds for
/// it inside its kind's field, and reads back to the row.
#[test]
fn a_rows_record_is_what_the_whole_state_holds_for_it() {
    let rows = [
        account("https://one", "https://one/dir", 1),
        account("", "", 0),
        proto::AcmeAccount::default(),
    ];
    for row in rows {
        let mut state = State::from(proto::State {
            rules: 4,
            ..Default::default()
        });
        let Ok(_) = state.put::<Accounts>(row.clone());
        let whole = state.encode();
        let mut left = whole.as_slice();
        let mut held = None;
        while !left.is_empty() {
            let (number, wire) = prost::encoding::decode_key(&mut left).expect("a key");
            match number {
                24 => {
                    let length = prost::encoding::decode_varint(&mut left).expect("a length");
                    let length = usize::try_from(length).expect("a length");
                    held = Some(left[..length].to_vec());
                    left = &left[length..];
                }
                _ => prost::encoding::skip_field(wire, number, &mut left, Default::default())
                    .expect("a field"),
            }
        }
        let kept = record(&row);
        assert_eq!(Some(kept.clone()), held);
        assert_eq!(kept, row.encode_to_vec());
        assert_eq!(from_record::<proto::AcmeAccount>(&kept), Ok(row));
    }
    assert!(from_record::<proto::AcmeAccount>(&[0x0A, 0x05, 0x61]).is_err());
}

/// Which kinds held as tables are kept row by row and which are not yet:
/// printed, so that a kind that lands without its key written as bytes is
/// seen, and held to the order of the list of kinds held.
#[test]
fn the_kinds_kept_row_by_row_are_held_and_in_the_states_order() {
    let kept: Vec<&str> = Tables::FIELDS
        .iter()
        .copied()
        .filter(|field| KEPT.contains(field))
        .collect();
    let not_yet: Vec<&str> = Tables::FIELDS
        .iter()
        .copied()
        .filter(|field| !KEPT.contains(field))
        .collect();
    println!("kept row by row: {kept:?}");
    println!("held, not yet kept row by row (kept whole with the rest): {not_yet:?}");
    assert_eq!(kept, KEPT, "every kind kept is held, in the order held");
}
