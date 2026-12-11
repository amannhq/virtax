//! The points machines were captured at, and what was taken of each point
//! (its memory and disks), hidden points included.

use virtax_machine::proto as model;

use super::kinds::Feeds;
use super::table::Kind;
use crate::proto;
use crate::{index, indexes};

/// The points, by id: a capture puts a new one last (its id is fresh), and
/// a point is otherwise changed in place or removed.
pub struct Points;

impl Kind for Points {
    const FIELD: &'static str = "points";
    type Key = String;
    type Row = model::Point;
    type Indexes = PointIndexes;

    fn key(row: &model::Point) -> String {
        row.id.clone()
    }
}

index!(
    /// The points holding a frozen disk, one entry for each of a point's
    /// disks.
    pub ByDisk on Points: String = |point| point.disks.iter().map(|disk| disk.disk.clone())
);

indexes!(pub PointIndexes for Points { ByDisk });

impl Feeds for Points {}

/// What was taken of each point, by the point (a hidden one too): a report
/// that a point was taken puts it in place or last, and it is otherwise
/// changed in place or removed.
pub struct Taken;

impl Kind for Taken {
    const FIELD: &'static str = "taken";
    type Key = String;
    type Row = proto::PointTaken;
    type Indexes = TakenIndexes;

    fn key(row: &proto::PointTaken) -> String {
        row.point.clone()
    }
}

index!(
    /// What was taken of the points of a machine, by the machine it is tied
    /// to: a row tied to none is in no entry.
    pub ByMachine on Taken: String = |taken| (!taken.machine.is_empty()).then(|| taken.machine.clone())
);

indexes!(pub TakenIndexes for Taken { ByMachine });

impl Feeds for Taken {}

/// `rest` with `points` and `taken` put in their order, for the tests that
/// build a state by hand.
#[cfg(test)]
pub(crate) fn holding(
    rest: proto::State,
    points: impl IntoIterator<Item = model::Point>,
    taken: impl IntoIterator<Item = proto::PointTaken>,
) -> super::State {
    let mut state = super::State::from(rest);
    for point in points {
        let Ok(_) = state.put::<Points>(point);
    }
    for taken in taken {
        let Ok(_) = state.put::<Taken>(taken);
    }
    let _ = state.take_touched();
    state
}
