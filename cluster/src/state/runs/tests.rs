use std::collections::BTreeMap;

use super::{PLACE, RunKey, Runs, Wrote};
use crate::proto;
use crate::proto::segment::Use;

struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below.max(1)
    }
}

fn layer(name: &str) -> Option<proto::StoredLayerName> {
    Some(proto::StoredLayerName {
        name: Some(proto::stored_layer_name::Name::Disk(String::from(name))),
    })
}

fn drawn_use(dice: &mut Dice) -> Option<Use> {
    match dice.roll(4) {
        0 => None,
        1 => Some(Use::Sealed(proto::segment::Sealed {
            layer: layer(&format!("d{}", dice.roll(2))),
        })),
        _ => Some(Use::Held(proto::segment::Held {
            by: format!("w{}", dice.roll(2)),
            layer: layer(&format!("d{}", dice.roll(2))),
            incarnation: 1,
            sequence: dice.roll(2),
        })),
    }
}

/// The places as a bitmap of uses, one entry a place somebody has.
type Model = BTreeMap<RunKey, Use>;

fn of_model(model: &Model) -> Vec<proto::Segment> {
    model
        .iter()
        .map(|((on, at), r#use)| proto::Segment {
            on: on.clone(),
            at: *at,
            r#use: Some(r#use.clone()),
        })
        .collect()
}

/// Runs that lie apart, each a place or more, none beside another of the
/// same use: the one way to write the places as runs.
fn whole(runs: &Runs) -> Result<(), String> {
    let mut last: Option<(&RunKey, &super::Run)> = None;
    for (key, run) in runs.rows() {
        if run.length == 0 {
            return Err(format!("{key:?} is empty"));
        }
        if let Some((before, previous)) = last
            && before.0 == key.0
        {
            let end = before.1 + previous.length * PLACE;
            if end > key.1 {
                return Err(format!("{before:?} runs into {key:?}"));
            }
            if end == key.1 && previous.r#use == run.r#use {
                return Err(format!("{before:?} and {key:?} are not joined"));
            }
        }
        last = Some((key, run));
    }
    Ok(())
}

#[test]
fn the_runs_hold_what_a_bitmap_of_the_places_holds_after_every_write() {
    for seed in 1..=64_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut model = Model::new();
        let mut runs = Runs::default();
        for step in 0..600 {
            let on = format!("storage-{}", dice.roll(2));
            let at = dice.roll(48) * PLACE;
            let r#use = drawn_use(&mut dice);
            let wrote = runs.set(&on, at, r#use.clone());
            match r#use {
                Some(r#use) => model.insert((on.clone(), at), r#use),
                None => model.remove(&(on.clone(), at)),
            };
            assert_eq!(
                runs.places().collect::<Vec<_>>(),
                of_model(&model),
                "seed {seed} step {step}: the places"
            );
            whole(&runs).unwrap_or_else(|why| panic!("seed {seed} step {step}: {why}"));
            assert!(
                wrote.len() <= 5,
                "seed {seed} step {step}: a write touches a few runs: {wrote:?}"
            );
            assert_eq!(
                Runs::of(of_model(&model).iter()),
                runs,
                "seed {seed} step {step}: the runs written are the runs the places make"
            );
            for probe in 0..4 {
                let at = dice.roll(50) * PLACE;
                let on = format!("storage-{}", probe % 2);
                assert_eq!(
                    runs.use_at(&on, at),
                    model.get(&(on.clone(), at)),
                    "seed {seed} step {step}: {on} at {at}"
                );
                let to = at + dice.roll(20) * PLACE;
                let counted = model.range((on.clone(), at)..(on.clone(), to)).count() as u64;
                assert_eq!(
                    runs.taken_in(&on, at, to),
                    counted,
                    "seed {seed} step {step}: taken in {on} from {at} to {to}"
                );
            }
        }
    }
}

#[test]
fn what_a_write_says_it_wrote_makes_the_runs_from_the_runs_before() {
    for seed in 1..=32_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
        let mut runs = Runs::default();
        let mut kept: BTreeMap<RunKey, super::Run> = BTreeMap::new();
        for step in 0..400 {
            let on = format!("storage-{}", dice.roll(2));
            let at = dice.roll(32) * PLACE;
            for wrote in runs.set(&on, at, drawn_use(&mut dice)) {
                match wrote {
                    Wrote::Put(key, run) => {
                        kept.insert(key, run);
                    }
                    Wrote::Gone(key) => {
                        kept.remove(&key);
                    }
                }
            }
            let held: BTreeMap<RunKey, super::Run> = runs
                .rows()
                .map(|(key, run)| (key.clone(), run.clone()))
                .collect();
            assert_eq!(
                kept, held,
                "seed {seed} step {step}: a keep of what was written"
            );
        }
    }
}

#[test]
fn a_place_listed_twice_takes_its_first_listing_s_use() {
    let place = |at: u64, r#use: Option<Use>| proto::Segment {
        on: String::from("storage-1"),
        at,
        r#use,
    };
    let sealed = Some(Use::Sealed(proto::segment::Sealed { layer: layer("d1") }));
    let free = Some(Use::Free(proto::segment::Free {}));
    let listed = [
        place(0, sealed.clone()),
        place(PLACE, free.clone()),
        place(PLACE, sealed.clone()),
        place(2 * PLACE, sealed.clone()),
        place(0, free),
    ];
    let runs = Runs::of(listed.iter());
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_eq!(runs.use_at("storage-1", 0), sealed.as_ref());
    assert_eq!(runs.use_at("storage-1", PLACE), None);
    assert_eq!(runs.use_at("storage-1", 2 * PLACE), sealed.as_ref());
}

#[test]
fn places_named_by_runs_are_the_places_the_runs_were_made_of() {
    for seed in 1..=32_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let places: std::collections::BTreeSet<(String, u64)> = (0..dice.roll(200))
            .map(|_| (format!("storage-{}", dice.roll(2)), dice.roll(80) * PLACE))
            .collect();
        let runs = super::runs_of(places.iter().cloned().chain(places.iter().cloned()));
        let named: std::collections::BTreeSet<(String, u64)> = super::places_of(&runs)
            .map(|(on, at)| (String::from(on), at))
            .collect();
        assert_eq!(named, places, "seed {seed}");
        assert!(
            runs.windows(2)
                .all(|pair| pair[0].on != pair[1].on
                    || pair[0].at + pair[0].length * PLACE < pair[1].at),
            "seed {seed}: runs side by side are joined: {runs:?}"
        );
    }
}

#[test]
fn a_stretch_given_one_use_makes_the_runs_its_places_given_it_one_by_one_make() {
    for seed in 1..=64_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
        let mut together = Runs::default();
        let mut one_by_one = Runs::default();
        for step in 0..300 {
            let on = format!("storage-{}", dice.roll(2));
            let r#use = drawn_use(&mut dice);
            if dice.roll(5) == 0 {
                let at = dice.roll(40) * PLACE + 4096;
                together.set(&on, at, r#use.clone());
                one_by_one.set(&on, at, r#use);
            } else {
                let from = dice.roll(40) * PLACE;
                let count = 1 + dice.roll(8);
                together.set_range(&on, from, count, r#use.clone());
                for n in 0..count {
                    one_by_one.set(&on, from + n * PLACE, r#use.clone());
                }
            }
            assert_eq!(together, one_by_one, "seed {seed} step {step}");
            assert_eq!(
                together,
                Runs::of(together.places().collect::<Vec<_>>().iter()),
                "seed {seed} step {step}: the runs the places make"
            );
        }
    }
}
