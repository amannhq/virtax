use super::*;

fn filtered(map: &ExtentMap, from: u64, to: u64) -> Vec<Extent> {
    let mut all: Vec<Extent> = map
        .extents()
        .into_iter()
        .filter(|extent| extent.place.is_some_and(|at| at >= from && at < to))
        .collect();
    all.sort_by_key(|extent| (extent.place, extent.sector));
    all
}

fn indexed_as_it_is(map: &ExtentMap) {
    let data: BTreeMap<(u64, u64), u64> = map
        .runs
        .iter()
        .filter_map(|(&start, run)| match run.place {
            Place::Data(at) => Some(((at, start), run.sectors)),
            Place::Zero => None,
        })
        .collect();
    assert_eq!(
        map.by_place, data,
        "the index holds every run with data and nothing else"
    );
}

#[test]
fn the_runs_of_a_stretch_of_the_log_are_found_as_a_walk_of_the_whole_map_finds_them() {
    let segment = 64 * 512;
    let mut map = ExtentMap::default();
    map.count_in(segment);
    let mut seed = 23u64;
    let mut log = 512u64;
    for round in 0..4000u64 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let sector = (seed >> 33) % 1200;
        let sectors = 1 + (seed >> 20) % 48;
        let place = if round % 9 == 0 {
            Place::Zero
        } else {
            if log % segment + sectors * 512 > segment {
                log = (log / segment + 1) * segment + 512;
            }
            let at = log;
            log += sectors * 512;
            Place::Data(at)
        };
        map.set(sector, sectors, place);
        indexed_as_it_is(&map);
        let ordinal = (seed >> 7) % (log / segment + 1);
        let (from, to) = (ordinal * segment, (ordinal + 1) * segment);
        let mut placed = map.extents_placed(from, to);
        placed.sort_by_key(|extent| (extent.place, extent.sector));
        assert_eq!(placed, filtered(&map, from, to), "after round {round}");
    }
    let again = ExtentMap::from_extents(&map.extents());
    indexed_as_it_is(&again);
}

#[test]
fn a_map_copied_a_piece_at_a_time_is_the_whole_map() {
    let mut map = ExtentMap::default();
    for index in 0..1000u64 {
        map.set(index * 3, 2, Place::Data(4096 + index * 8192));
    }
    let mut copied = Vec::new();
    let mut after = 0;
    loop {
        let (piece, next) = map.extents_from(after, 64);
        copied.extend(piece);
        match next {
            Some(next) => after = next,
            None => break,
        }
    }
    assert_eq!(copied, map.extents());
}
