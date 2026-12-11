//! A worker's report that a point was taken, for a point the agreed state has
//! as failed, is answered refused at the door and never proposed; the rest of
//! a batch it came in goes on, each report answered where it stood.

use super::*;
use crate::apply::{Answer, Outcome};
use crate::proto::{self, change, report_outcomes, reported};

fn report(reported: reported::Reported, sequence: u64) -> proto::Reported {
    proto::Reported {
        reported: Some(reported),
        by: String::from("worker-0"),
        incarnation: 1,
        sequence,
        made_of: None,
    }
}

fn taken(point: &str, sequence: u64) -> proto::Reported {
    report(
        reported::Reported::Taken(proto::TakenHere {
            point: point.into(),
            of: Some(proto::Taken::default()),
            machine: "mch_1".into(),
        }),
        sequence,
    )
}

fn waiting(sequence: u64) -> proto::Reported {
    report(
        reported::Reported::Waiting(reported::Waiting {
            machine: "mch_1".into(),
            why: Some("a word".into()),
        }),
        sequence,
    )
}

fn state() -> crate::state::State {
    crate::state::points::holding(
        proto::State::default(),
        [
            virtax_machine::proto::Point {
                id: "pnt_failed".into(),
                of: "mch_1".into(),
                failed: Some("its machine stopped before the point's state was kept".into()),
                ..Default::default()
            },
            virtax_machine::proto::Point {
                id: "pnt_fine".into(),
                of: "mch_1".into(),
                ..Default::default()
            },
        ],
        [],
    )
}

fn refused_as_failed(refusal: &crate::apply::Refusal) -> bool {
    refusal.detail_type == "virtax.machine.PointFailed"
}

#[test]
fn a_taken_of_a_failed_point_alone_is_refused_and_nothing_is_left_to_propose() {
    let change = Change {
        change: Some(change::Change::Reported(taken("pnt_failed", 1))),
    };
    let (left, refused) = without_taken_of_failed(&state(), change);
    assert!(left.is_none(), "nothing is proposed");
    let [(0, refusal)] = refused.as_slice() else {
        panic!("one refusal where it stood: {refused:?}");
    };
    assert!(refused_as_failed(refusal));
}

#[test]
fn a_taken_of_a_point_not_failed_is_proposed_as_it_is() {
    let change = Change {
        change: Some(change::Change::Reported(taken("pnt_fine", 1))),
    };
    let (left, refused) = without_taken_of_failed(&state(), change.clone());
    assert_eq!(left, Some(change));
    assert!(refused.is_empty());
}

#[test]
fn a_batch_goes_on_without_the_taken_of_a_failed_point_and_each_report_is_answered_where_it_stood()
{
    let change = Change {
        change: Some(change::Change::ReportedMany(proto::ReportedMany {
            reports: vec![waiting(1), taken("pnt_failed", 2), taken("pnt_fine", 3)],
        })),
    };
    let (left, refused) = without_taken_of_failed(&state(), change);
    assert_eq!(
        left,
        Some(Change {
            change: Some(change::Change::ReportedMany(proto::ReportedMany {
                reports: vec![waiting(1), taken("pnt_fine", 3)],
            })),
        }),
        "the rest of the batch is proposed, in its order"
    );
    let answered = |what: &str| report_outcomes::Outcome {
        outcome: Some(report_outcomes::outcome::Outcome::Answered(
            report_outcomes::Answered {
                type_name: what.into(),
                bytes: Vec::new(),
            },
        )),
    };
    let rest = Outcome::Done(Answer::of(&proto::ReportOutcomes {
        outcomes: vec![answered("first"), answered("third")],
    }));
    let Some(Outcome::Done(answer)) = with_refused(Some(rest), refused) else {
        panic!("a batch is answered with one outcome for each report");
    };
    let told = proto::ReportOutcomes::decode(answer.bytes.as_slice()).unwrap();
    let kinds: Vec<String> = told
        .outcomes
        .iter()
        .map(|each| match &each.outcome {
            Some(report_outcomes::outcome::Outcome::Answered(answered)) => {
                answered.type_name.clone()
            }
            Some(report_outcomes::outcome::Outcome::Refused(refused)) => {
                refused.detail_type.clone()
            }
            None => String::from("none"),
        })
        .collect();
    assert_eq!(kinds, vec!["first", "virtax.machine.PointFailed", "third"]);
}

#[test]
fn a_batch_of_only_takens_of_failed_points_is_answered_all_refused() {
    let change = Change {
        change: Some(change::Change::ReportedMany(proto::ReportedMany {
            reports: vec![taken("pnt_failed", 1), taken("pnt_failed", 2)],
        })),
    };
    let (left, refused) = without_taken_of_failed(&state(), change);
    assert!(left.is_none());
    let Some(Outcome::Done(answer)) = with_refused(None, refused) else {
        panic!("answered as a batch");
    };
    let told = proto::ReportOutcomes::decode(answer.bytes.as_slice()).unwrap();
    assert_eq!(told.outcomes.len(), 2);
    assert!(told.outcomes.iter().all(|each| matches!(
        &each.outcome,
        Some(report_outcomes::outcome::Outcome::Refused(refused)) if refused.detail_type == "virtax.machine.PointFailed"
    )));
}
