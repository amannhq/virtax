//! The map built in bulk holds what one insert at a time built.

use super::*;

/// A small random number generator, so that each case is the same every run.
struct Seeded(u64);

impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, most: u64) -> u64 {
        self.next() % most
    }
}

/// `count` runs in the order of their sectors, with holes between some, data
/// placed all over the log and some runs of zeros: a busy disk's layer.
fn layer(count: usize, seed: u64) -> Vec<Extent> {
    let mut random = Seeded(seed);
    let mut sector = 0;
    (0..count)
        .map(|_| {
            sector += random.below(4);
            let sectors = 1 + random.below(64);
            let extent = Extent {
                sector,
                sectors,
                place: (random.below(10) != 0).then(|| random.below(1 << 36) / 512 * 512),
            };
            sector += sectors;
            extent
        })
        .collect()
}

fn same(extents: &[Extent]) {
    let bulk = ExtentMap::from_extents(extents);
    let one_by_one = ExtentMap::from_extents_one_by_one(extents);
    assert_eq!(bulk.runs.len(), one_by_one.runs.len());
    assert!(bulk.runs == one_by_one.runs, "the runs differ");
    assert!(
        bulk.by_place == one_by_one.by_place,
        "the runs by place differ"
    );
    let (mut bulk, mut one_by_one) = (bulk, one_by_one);
    bulk.count_in(64 << 20);
    one_by_one.count_in(64 << 20);
    assert!(
        bulk.live.bytes == one_by_one.live.bytes,
        "the live bytes differ"
    );
}

#[test]
fn a_layer_s_runs_in_sector_order_make_the_same_map_in_bulk() {
    same(&layer(2_000_000, 1));
}

#[test]
fn runs_out_of_order_and_starting_at_one_sector_make_the_same_map_in_bulk() {
    let mut extents = layer(500_000, 2);
    let mut random = Seeded(3);
    for at in (1..extents.len()).rev() {
        let other = usize::try_from(random.below(u64::try_from(at).unwrap() + 1)).unwrap();
        extents.swap(at, other);
    }
    let again: Vec<Extent> = (0..100_000)
        .map(|_| {
            let mut extent = extents[usize::try_from(random.below(500_000)).unwrap()];
            extent.place = Some(random.below(1 << 30) / 512 * 512);
            extent.sectors = 1 + random.below(8);
            extent
        })
        .collect();
    extents.extend(again);
    same(&extents);
}

#[test]
fn runs_that_cut_into_or_cover_earlier_ones_make_the_same_map_in_bulk() {
    let mut extents = layer(200_000, 4);
    let mut random = Seeded(5);
    let cutting: Vec<Extent> = (0..50_000)
        .map(|_| {
            let under = extents[usize::try_from(random.below(200_000)).unwrap()];
            Extent {
                sector: under.sector + random.below(under.sectors) + u64::from(under.sectors == 1),
                sectors: 1 + random.below(200),
                place: (random.below(4) != 0).then(|| random.below(1 << 30) / 512 * 512),
            }
        })
        .collect();
    extents.extend(cutting);
    same(&extents);
}

#[test]
#[ignore = "a figure, not a check: run in release with --nocapture"]
fn the_time_to_build_a_busy_disk_s_map() {
    let extents = layer(8_900_000, 6);
    let started = std::time::Instant::now();
    let one_by_one = ExtentMap::from_extents_one_by_one(&extents);
    let before = started.elapsed();
    drop(one_by_one);
    let started = std::time::Instant::now();
    let bulk = ExtentMap::from_extents(&extents);
    let after = started.elapsed();
    println!(
        "{} extents: one insert at a time {} ms, in bulk {} ms",
        bulk.len(),
        before.as_millis(),
        after.as_millis()
    );
}
