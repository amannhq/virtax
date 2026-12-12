//! What a worker reads of the agreed places to know which places of its own
//! pieces are taken and which of its grants the cluster holds: the places in
//! its pieces and its grants, never the whole pool.

#![allow(deprecated, reason = "tests build and read agreed states whole")]

use super::*;
use virtax_cluster::state::cost_of;

const GRID: u64 = 64 << 20;

struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below.max(1)
    }
}

fn place(on: &str, at: u64, r#use: segment::Use) -> cluster::Segment {
    cluster::Segment {
        on: on.into(),
        at,
        r#use: Some(r#use),
    }
}

fn held(by: &str) -> segment::Use {
    segment::Use::Held(segment::Held {
        by: by.into(),
        layer: None,
        ..Default::default()
    })
}

fn sealed() -> segment::Use {
    segment::Use::Sealed(segment::Sealed { layer: None })
}

fn free() -> segment::Use {
    segment::Use::Free(segment::Free {})
}

fn piece(on: &str, from: u64, to: u64) -> Stretch {
    Stretch {
        on: on.into(),
        from,
        to,
    }
}

/// What the walk of every place gave: each place any listing holds or seals,
/// kept where it lies in `pieces`.
fn held_by_walk(agreed: &Agreed, pieces: &[Stretch]) -> Places {
    let mut held = Places::default();
    for place in agreed.segments().iter() {
        let taken = matches!(
            place.r#use,
            Some(segment::Use::Held(_) | segment::Use::Sealed(_))
        );
        let inside = pieces
            .iter()
            .any(|piece| piece.on.0 == place.on && (piece.from..piece.to).contains(&place.at));
        if taken && inside {
            held.insert(PoolVolumeName::from(place.on.as_str()), place.at);
        }
    }
    held
}

/// Every place any listing holds or seals, as the walk gave it.
fn taken_by_walk(agreed: &Agreed) -> Places {
    let mut taken = Places::default();
    for place in agreed.segments().iter() {
        if matches!(
            place.r#use,
            Some(segment::Use::Held(_) | segment::Use::Sealed(_))
        ) {
            taken.insert(PoolVolumeName::from(place.on.as_str()), place.at);
        }
    }
    taken
}

/// Two volumes of 65,536 places each, every fourth held or sealed.
fn large() -> Agreed {
    let mut places = Vec::new();
    for on in ["storage-1", "storage-2"] {
        for index in 0..65_536_u64 {
            let r#use = match index % 8 {
                0 => held("worker-2"),
                4 => sealed(),
                _ => free(),
            };
            places.push(place(on, index * GRID, r#use));
        }
    }
    Agreed::from_ordered(cluster::State::default(), places)
}

#[test]
fn a_worker_reads_the_places_of_its_own_pieces_and_its_grants_and_walks_none() {
    let agreed = large();
    let pieces = [piece("storage-1", 1 << 40, (1 << 40) + (16 * GRID))];
    let mut held = Places::default();
    let read = cost_of(|| held = held_places(&agreed, &pieces));
    assert_eq!(held.0.values().map(BTreeSet::len).sum::<usize>(), 4);
    assert!(
        read.fits(16, 0),
        "the taken places of a piece of 16 places read those places: {read:?}"
    );
    let mut granted = Places::default();
    for index in 0..10 {
        granted.insert("storage-2".into(), (100 + index) * GRID);
    }
    let kept = cost_of(|| keep_until_agreed(&mut granted, &agreed));
    assert_eq!(granted.0.values().map(BTreeSet::len).sum::<usize>(), 7);
    assert!(
        kept.fits(10, 0),
        "ten grants checked read their ten places: {kept:?}"
    );
}

#[test]
fn what_a_worker_reads_of_its_pieces_and_grants_is_what_walking_every_place_finds() {
    for seed in 1..=32_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let span = if seed % 2 == 0 { 3_000 } else { 200 };
        let drawn = |dice: &mut Dice| {
            let on = format!("storage-{}", dice.roll(2) + 1);
            let at = dice.roll(span) * GRID + if dice.roll(10) == 0 { 4096 } else { 0 };
            (on, at)
        };
        let places: Vec<cluster::Segment> = (0..dice.roll(500))
            .map(|_| {
                let (on, at) = drawn(&mut dice);
                let r#use = match dice.roll(3) {
                    0 => held(&format!("worker-{}", dice.roll(3))),
                    1 => sealed(),
                    _ => free(),
                };
                place(&on, at, r#use)
            })
            .collect();
        let agreed = Agreed::from_ordered(cluster::State::default(), places);
        let pieces: Vec<Stretch> = (0..dice.roll(4))
            .map(|_| {
                let (on, from) = drawn(&mut dice);
                piece(
                    &on,
                    from,
                    from + dice.roll(1_200) * GRID + dice.roll(2) * 4096,
                )
            })
            .collect();
        assert_eq!(
            held_places(&agreed, &pieces).0,
            held_by_walk(&agreed, &pieces).0,
            "seed {seed}: the taken places of {pieces:?}"
        );
        let mut granted = Places::default();
        for _ in 0..dice.roll(60) {
            let (on, at) = drawn(&mut dice);
            granted.insert(on.into(), at);
        }
        let mut walked = Places(granted.0.clone());
        let taken = taken_by_walk(&agreed);
        walked.retain(|on, at| !taken.holds(on, at));
        keep_until_agreed(&mut granted, &agreed);
        assert_eq!(granted.0, walked.0, "seed {seed}: the grants kept");
    }
}

fn fitted() -> Fitted {
    Fitted {
        kernel: "/kernel".into(),
        command_line: String::new(),
        firmware: None,
        inside: None,
        kek: None,
    }
}

fn layered(name: Option<cluster::stored_layer_name::Name>) -> Option<cluster::StoredLayerName> {
    name.map(|name| cluster::StoredLayerName { name: Some(name) })
}

/// What the view's walk of every place made of the places: every place first
/// listed held or sealed, each disk layer's places in the order listed, and
/// the memory layers some place is held or sealed for.
type Walked = (
    BTreeSet<(PoolVolumeName, u64)>,
    BTreeMap<LayerName, Vec<(PoolVolumeName, u64, NodeName)>>,
    BTreeSet<MemoryLayerName>,
);

fn view_by_walk(agreed: &Agreed) -> Walked {
    let mut seen = BTreeSet::new();
    let (mut occupied, mut layers, mut memory) = Walked::default();
    for segment in agreed.segments().iter() {
        if !seen.insert((segment.on.clone(), segment.at)) {
            continue;
        }
        let (by, layer) = match &segment.r#use {
            Some(segment::Use::Held(held)) => (held.by.as_str(), held.layer.as_ref()),
            Some(segment::Use::Sealed(sealed)) => ("", sealed.layer.as_ref()),
            Some(segment::Use::Free(_)) | None => continue,
        };
        let on = PoolVolumeName::from(segment.on.as_str());
        occupied.insert((on.clone(), segment.at));
        match layer.and_then(|layer| layer.name.as_ref()) {
            Some(cluster::stored_layer_name::Name::Disk(name)) => layers
                .entry(LayerName::from(name.as_str()))
                .or_insert_with(Vec::new)
                .push((on, segment.at, NodeName::from(by))),
            Some(cluster::stored_layer_name::Name::Memory(name)) => {
                memory.insert(MemoryLayerName::from(name.as_str()));
            }
            _ => {}
        }
    }
    (occupied, layers, memory)
}

#[test]
fn the_view_built_through_the_indexes_is_what_walking_every_place_made() {
    use cluster::stored_layer_name::Name;
    for seed in 1..=32_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
        let places: Vec<cluster::Segment> = (0..dice.roll(400))
            .map(|_| {
                let on = format!("storage-{}", dice.roll(2) + 1);
                let at = dice.roll(120) * GRID + if dice.roll(10) == 0 { 4096 } else { 0 };
                let layer = layered(match dice.roll(5) {
                    0 => None,
                    1 => Some(Name::Memory(format!("m{}", dice.roll(4)))),
                    2 => Some(Name::State(format!("p{}", dice.roll(4)))),
                    _ => Some(Name::Disk(format!("d{}", dice.roll(6)))),
                });
                let r#use = match dice.roll(3) {
                    0 => segment::Use::Held(segment::Held {
                        by: format!("worker-{}", dice.roll(3)),
                        layer,
                        ..Default::default()
                    }),
                    1 => segment::Use::Sealed(segment::Sealed { layer }),
                    _ => free(),
                };
                place(&on, at, r#use)
            })
            .collect();
        let agreed = Agreed::from_ordered(cluster::State::default(), places);
        let view = from_cluster(&agreed, &fitted());
        let (occupied, layers, memory) = view_by_walk(&agreed);
        assert_eq!(view.occupied, occupied, "seed {seed}: the places occupied");
        let viewed: BTreeMap<LayerName, Vec<(PoolVolumeName, u64, NodeName)>> = view
            .layers
            .iter()
            .filter(|(_, layer)| !layer.segments.is_empty())
            .map(|(name, layer)| {
                (
                    name.clone(),
                    layer
                        .segments
                        .iter()
                        .map(|placed| (placed.on.clone(), placed.at, placed.by.clone()))
                        .collect(),
                )
            })
            .collect();
        assert_eq!(viewed, layers, "seed {seed}: each disk layer's places");
        assert_eq!(
            view.memory_placed, memory,
            "seed {seed}: the memory layers placed"
        );
    }
}
