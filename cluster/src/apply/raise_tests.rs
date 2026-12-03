use super::*;

fn raise(to: u32) -> proto::Change {
    proto::Change {
        change: Some(Change::RaiseRules(proto::RaiseRules { to })),
    }
}

#[test]
fn the_rules_are_raised_from_the_change_on_and_never_lowered_or_raised_to_what_is_agreed() {
    let mut state = proto::State::default();
    assert_eq!(crate::rules_of(&state), 1);
    let refused = |state: &mut proto::State, to: u32| {
        let before = state.clone();
        let outcome = apply(state, raise(to));
        assert!(
            matches!(outcome, Outcome::Refused(_)),
            "a raise to {to}: {outcome:?}"
        );
        assert!(*state == before, "a refused raise changes nothing");
    };
    refused(&mut state, 1);
    refused(&mut state, 0);
    assert!(matches!(apply(&mut state, raise(3)), Outcome::Done(_)));
    assert_eq!(crate::rules_of(&state), 3);
    refused(&mut state, 3);
    refused(&mut state, 2);
    assert!(matches!(apply(&mut state, raise(4)), Outcome::Done(_)));
    assert_eq!(state.rules, 4);
}
