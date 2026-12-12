use std::collections::BTreeMap;

use super::super::{Keeper, KeptAt};
use crate::proto;
use crate::proto::segment::Use;
use crate::state::State;
use crate::state::runs::{PLACE, Run, RunKey, Runs};

struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below.max(1)
    }
}

fn disk(name: &str) -> proto::StoredLayerName {
    proto::StoredLayerName {
        name: Some(proto::stored_layer_name::Name::Disk(String::from(name))),
    }
}

fn held(by: &str, layer: &str) -> Use {
    Use::Held(proto::segment::Held {
        by: String::from(by),
        layer: Some(disk(layer)),
        incarnation: 1,
        sequence: 1,
    })
}

/// What the store keeps of the places: every run row, read back.
fn kept_runs(keeper: &Keeper) -> BTreeMap<RunKey, Run> {
    let snapshot = keeper.database.snapshot();
    super::read(&snapshot, &keeper.kinds[super::PLACES])
        .expect("the runs read back")
        .rows()
        .map(|(key, run)| (key.clone(), run.clone()))
        .collect()
}

fn runs_of(state: &State) -> BTreeMap<RunKey, Run> {
    state
        .runs()
        .rows()
        .map(|(key, run)| (key.clone(), run.clone()))
        .collect()
}

#[test]
fn the_store_keeps_the_places_as_the_runs_the_state_has_after_every_keep() {
    for seed in 1..=8_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let places: Vec<proto::Segment> = (0..dice.roll(300))
            .map(|_| proto::Segment {
                on: format!("storage-{}", dice.roll(2)),
                at: dice.roll(80) * PLACE,
                r#use: Some(match dice.roll(3) {
                    0 => held("w1", &format!("d{}", dice.roll(4))),
                    1 => Use::Sealed(proto::segment::Sealed {
                        layer: Some(disk(&format!("d{}", dice.roll(4)))),
                    }),
                    _ => Use::Free(proto::segment::Free {}),
                }),
            })
            .collect();
        let mut state = State::from_ordered(
            proto::State {
                rules: 5,
                ..Default::default()
            },
            places,
        );
        let _ = state.take_touched();
        let dir = tempfile::tempdir().expect("a directory");
        let place = dir.path().join("store");
        let at = KeptAt::default();
        let mut keeper = Keeper::fill(&place, &at, &state).expect("filled");
        assert_eq!(kept_runs(&keeper), runs_of(&state), "seed {seed}: the fill");
        for round in 0..30 {
            for _ in 0..dice.roll(12) {
                let on = format!("storage-{}", dice.roll(2));
                let at = dice.roll(90) * PLACE;
                let named = disk(&format!("d{}", dice.roll(4)));
                match dice.roll(4) {
                    0 | 1 => state.hold(&on, at, &held("w1", &format!("d{}", dice.roll(4)))),
                    2 => state.give_back("w1", Some(&named), &[proto::SegmentAt { on, at }]),
                    _ => state.free_layer(&named, dice.roll(2) == 0),
                }
            }
            let touched = state.take_touched();
            keeper.keep(&at, &touched, &state).expect("kept");
            assert_eq!(
                kept_runs(&keeper),
                runs_of(&state),
                "seed {seed} round {round}: the runs kept"
            );
            let (_, read) = keeper
                .read_in_key_order()
                .expect("read")
                .expect("a state kept");
            assert_eq!(
                read.runs(),
                &Runs::of(state.segments().iter()),
                "seed {seed} round {round}: the places read back make the same runs"
            );
            assert_eq!(
                read.encode_but(&super::super::apart()),
                state.encode_but(&super::super::apart()),
                "seed {seed} round {round}: the rest"
            );
        }
    }
}
