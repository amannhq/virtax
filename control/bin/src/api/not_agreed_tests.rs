use super::not_agreed;
use virtax_cluster::proto::{Applies, Health, Learner, Member, Worker, learner};
use virtax_cluster::state::{
    ControlApplied, ControlApplies, ControlBuild, ControlBuilds, Members, State,
};

fn worker(name: &str, to: u32) -> Member {
    let mut member = Member {
        node: Some(Learner {
            kind: Some(learner::Kind::Worker(Worker {
                name: String::from(name),
                ..Default::default()
            })),
        }),
        applies: Some(Applies { from: 1, to }),
        ..Default::default()
    };
    member.set_health(Health::Alive);
    member
}

/// A state where workers w2, w0 and w1 joined in that order and the control
/// nodes in `controls` said their builds in that order, every node but w0
/// applying only the first rules.
fn written(controls: [&str; 3]) -> State {
    let mut state = State::default();
    for (name, to) in [("w2", 1), ("w0", 4), ("w1", 1)] {
        let Ok(_) = state.put::<Members>(worker(name, to));
    }
    for node in controls {
        let _ =
            state.put::<ControlBuilds>(ControlBuild::new(String::from(node), String::from("b")));
        let _ = state.put::<ControlApplies>(ControlApplied::new(
            String::from(node),
            Applies { from: 1, to: 1 },
        ));
    }
    state
}

#[test]
fn a_refusal_for_rules_not_agreed_names_the_same_nodes_in_the_same_order_however_the_state_was_written()
 {
    let controls = ["ctl-0", "ctl-9", "ctl-3"].map(String::from);
    let one = not_agreed(&written(["ctl-2", "ctl-0", "ctl-1"]), &controls, 2);
    let two = not_agreed(&written(["ctl-1", "ctl-2", "ctl-0"]), &controls, 2);
    assert_eq!(one, two, "the same refusal, word for word");
    assert_eq!(
        one.waits_for,
        ["ctl-0", "ctl-1", "ctl-2", "w2", "w1", "ctl-9", "ctl-3"]
    );
}
