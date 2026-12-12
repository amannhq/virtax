//! A write of many rows is what a put or a delete of each in turn makes:
//! the same rows at the same places, the same bytes, the same counts
//! derived and the same rows touched, and a refusal at the same row with
//! the same clash and nothing changed.

use super::allocations::counted;
use super::holdings::Clashing;
use crate::proto;
use crate::state::{Accounts, Refused, State};

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides.max(1)
    }
}

fn account(issuer: &str, directory: &str, byte: u8) -> proto::AcmeAccount {
    proto::AcmeAccount {
        issuer: issuer.to_owned(),
        directory: directory.to_owned(),
        credentials: vec![byte],
    }
}

fn drawn(dice: &mut Dice, most: u64, directories: u64) -> Vec<proto::AcmeAccount> {
    let rows = dice.roll(most);
    let directories = 30 + dice.roll(directories);
    (0..rows)
        .map(|_| {
            account(
                &format!("i{}", dice.roll(40)),
                &format!("d{}", dice.roll(directories)),
                dice.roll(4) as u8,
            )
        })
        .collect()
}

fn held(dice: &mut Dice) -> State {
    let mut state = State::from(proto::State::default());
    for row in drawn(dice, 30, 30) {
        let _ = state.put::<Clashing>(row);
    }
    let _ = state.take_touched();
    state
}

fn alike(batch: &mut State, in_turn: &mut State, what: &str) {
    assert!(
        batch.table::<Clashing>() == in_turn.table::<Clashing>(),
        "{what}: the rows and their places"
    );
    assert_eq!(
        batch.derived(),
        in_turn.derived(),
        "{what}: what is derived"
    );
    assert_eq!(batch.encode(), in_turn.encode(), "{what}: the bytes");
    assert_eq!(
        batch.take_touched().of::<Clashing>().cloned(),
        in_turn.take_touched().of::<Clashing>().cloned(),
        "{what}: what is touched"
    );
}

fn put_in_turn(state: &mut State, rows: &[proto::AcmeAccount]) -> Result<(), (usize, String)> {
    for (position, row) in rows.iter().enumerate() {
        state
            .put::<Clashing>(row.clone())
            .map_err(|clash| (position, format!("{clash:?}")))?;
    }
    Ok(())
}

fn refused(refused: Refused<impl std::fmt::Debug>) -> (usize, String) {
    (refused.position, format!("{:?}", refused.clash))
}

#[test]
fn rows_put_at_once_are_what_a_put_of_each_in_turn_makes_or_the_same_refusal_with_nothing_changed()
{
    let mut refusals = 0;
    for seed in 1..=400_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let base = held(&mut dice);
        let earlier = drawn(&mut dice, 3, 30);
        let rows = drawn(&mut dice, 40, 60);
        let [mut state, mut in_turn, mut earlier_only] = [base.clone(), base.clone(), base];
        for copy in [&mut state, &mut in_turn, &mut earlier_only] {
            for row in &earlier {
                let _ = copy.put::<Clashing>(row.clone());
            }
        }
        let one_by_one = put_in_turn(&mut in_turn, &rows);
        let at_once = state.put_many::<Clashing>(rows).map_err(refused);
        assert_eq!(at_once, one_by_one, "seed {seed}: the answer");
        match at_once {
            Ok(()) => alike(&mut state, &mut in_turn, &format!("seed {seed}")),
            Err(_) => {
                refusals += 1;
                alike(
                    &mut state,
                    &mut earlier_only,
                    &format!("seed {seed}: a refused call changes nothing"),
                );
            }
        }
    }
    assert!(
        (40..=360).contains(&refusals),
        "the runs refuse some calls and take others ({refusals} of 400 refused)"
    );
}

#[test]
fn a_clash_at_the_first_the_middle_or_the_last_row_refuses_the_call_there_and_changes_nothing() {
    let mut state = State::from(proto::State::default());
    let _ = state.put::<Clashing>(account("held", "taken", 1));
    let _ = state.take_touched();
    for at in [0, 4, 9] {
        let rows: Vec<_> = (0..10)
            .map(|n| match n == at {
                true => account(&format!("new{n}"), "taken", 2),
                false => account(&format!("new{n}"), &format!("free{n}"), 2),
            })
            .collect();
        let before = state.clone();
        let mut in_turn = state.clone();
        let one_by_one = put_in_turn(&mut in_turn, &rows);
        let at_once = state.put_many::<Clashing>(rows).map_err(refused);
        assert_eq!(at_once, one_by_one, "a clash at row {at}");
        assert_eq!(at_once.map_err(|(position, _)| position), Err(at as usize));
        assert!(
            state.table::<Clashing>() == before.table::<Clashing>(),
            "row {at}: no row of the call is left"
        );
        assert_eq!(state.derived(), before.derived(), "row {at}: derived");
        assert!(state.take_touched().is_empty(), "row {at}: nothing touched");
    }
}

#[test]
fn a_key_given_twice_or_held_before_keeps_its_place_as_a_put_of_each_in_turn_does() {
    let mut state = State::from(proto::State::default());
    let _ = state.put::<Clashing>(account("a", "da", 1));
    let _ = state.put::<Clashing>(account("b", "db", 1));
    let _ = state.take_touched();
    let rows = vec![
        account("c", "dc", 1),
        account("a", "da2", 2),
        account("c", "dc2", 3),
        account("d", "dd", 1),
        account("a", "da3", 4),
    ];
    let mut in_turn = state.clone();
    assert_eq!(put_in_turn(&mut in_turn, &rows), Ok(()));
    assert_eq!(state.put_many::<Clashing>(rows).map_err(refused), Ok(()));
    alike(&mut state, &mut in_turn, "keys again");
}

#[test]
fn keys_taken_out_at_once_are_what_a_delete_of_each_in_turn_makes() {
    for seed in 1..=300_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1);
        let base = held(&mut dice);
        let earlier = drawn(&mut dice, 3, 30);
        let [mut state, mut in_turn] = [base.clone(), base];
        for copy in [&mut state, &mut in_turn] {
            for row in &earlier {
                let _ = copy.put::<Clashing>(row.clone());
            }
        }
        let keys: Vec<String> = (0..dice.roll(30))
            .map(|_| format!("i{}", dice.roll(50)))
            .collect();
        let taken = keys
            .iter()
            .filter(|key| in_turn.delete::<Clashing>(key).is_some())
            .count();
        assert_eq!(
            state.delete_many::<Clashing>(keys),
            taken,
            "seed {seed}: how many"
        );
        alike(&mut state, &mut in_turn, &format!("seed {seed}"));
    }
}

#[test]
fn a_range_taken_out_is_every_key_in_it_and_no_key_beside_it() {
    for seed in 1..=300_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x6c07_8965_4f6c_dd1d) | 1);
        let mut state = held(&mut dice);
        let low = format!("i{}", dice.roll(40));
        let high = format!("i{}", dice.roll(40));
        let (low, high) = match low <= high {
            true => (low, high),
            false => (high, low),
        };
        let mut in_turn = state.clone();
        let keys: Vec<String> = in_turn
            .table::<Clashing>()
            .scan(low.clone()..high.clone())
            .map(|row| row.issuer.clone())
            .collect();
        for key in &keys {
            let _ = in_turn.delete::<Clashing>(key);
        }
        let mut inclusive = state.clone();
        let mut inclusive_in_turn = state.clone();
        assert_eq!(
            state.delete_range::<Clashing>(low.clone()..high.clone()),
            keys.len(),
            "seed {seed}: how many"
        );
        alike(
            &mut state,
            &mut in_turn,
            &format!("seed {seed}, {low}..{high}"),
        );
        let inclusive_keys: Vec<String> = inclusive_in_turn
            .table::<Clashing>()
            .scan(low.clone()..=high.clone())
            .map(|row| row.issuer.clone())
            .collect();
        for key in &inclusive_keys {
            let _ = inclusive_in_turn.delete::<Clashing>(key);
        }
        assert_eq!(
            inclusive.delete_range::<Clashing>(low.clone()..=high.clone()),
            inclusive_keys.len(),
            "seed {seed}: how many, {low}..={high}"
        );
        alike(
            &mut inclusive,
            &mut inclusive_in_turn,
            &format!("seed {seed}, {low}..={high}"),
        );
    }
}

#[test]
fn rows_put_at_once_feed_what_is_derived_once_a_call_not_once_a_row() {
    let rows: Vec<_> = (0..2_000)
        .map(|n| account(&format!("i{n:05}"), &format!("d{}", n % 2), 1))
        .collect();
    let mut base = State::from(proto::State::default());
    let _ = base.put::<Accounts>(account("first", "d0", 1));
    let _ = base.take_touched();
    let mut in_turn = base.clone();
    let one_by_one = counted(|| {
        for row in rows.clone() {
            let Ok(_) = in_turn.put::<Accounts>(row);
        }
    });
    let mut at_once = base.clone();
    let batch = counted(|| {
        let Ok(()) = at_once.put_many::<Accounts>(rows.clone());
    });
    assert_eq!(at_once.derived(), in_turn.derived());
    assert!(
        batch + 1_000 <= one_by_one,
        "fed once a call: {batch} allocations at once against {one_by_one} one by one"
    );
}
