use std::cell::Cell;

use tonic::Status;
use virtax_cluster::proto::{ApprovedPairing, WaitingPairing};

use super::{no_such_pairing, taken_once_approved};

/// Where a pairing stands: not there, waiting, or approved.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stands {
    Gone,
    Waiting,
    Approved,
}

/// A control node whose copy of the state (`seen`) may be behind the
/// leader's; it catches up while it waits for a pairing to appear. While it
/// waits for a pairing it has as waiting, the person approves it.
struct Follower {
    seen: Cell<Stands>,
    leader: Cell<Stands>,
    taken: Cell<usize>,
}

impl Follower {
    fn new(seen: Stands, leader: Stands) -> Self {
        Self {
            seen: Cell::new(seen),
            leader: Cell::new(leader),
            taken: Cell::new(0),
        }
    }

    fn approved(&self) -> impl Future<Output = Option<bool>> {
        let answer = match self.seen.get() {
            Stands::Gone => Some(false),
            Stands::Approved => Some(true),
            Stands::Waiting => {
                self.leader.set(Stands::Approved);
                self.seen.set(Stands::Approved);
                Some(true)
            }
        };
        std::future::ready(answer)
    }

    fn appears(&self) -> impl Future<Output = bool> {
        self.seen.set(self.leader.get());
        std::future::ready(self.seen.get() != Stands::Gone)
    }

    fn take(&self) -> impl Future<Output = Result<WaitingPairing, Status>> {
        self.taken.set(self.taken.get() + 1);
        let answer = if self.leader.get() == Stands::Approved {
            self.leader.set(Stands::Gone);
            Ok(WaitingPairing {
                id: "prg_p".to_owned(),
                approved: Some(ApprovedPairing::default()),
                ..Default::default()
            })
        } else {
            Err(Status::not_found("no such pairing waits"))
        };
        self.seen.set(self.leader.get());
        std::future::ready(answer)
    }

    async fn paired(&self) -> Result<WaitingPairing, Status> {
        taken_once_approved(|| self.approved(), || self.appears(), || self.take()).await
    }
}

fn same(answered: &Status, before: &Status) {
    assert_eq!(answered.code(), before.code());
    assert_eq!(answered.message(), before.message());
    assert_eq!(answered.details(), before.details());
}

#[tokio::test]
async fn a_pairing_approved_on_the_leader_that_this_node_has_not_seen_yet_is_taken() {
    let follower = Follower::new(Stands::Gone, Stands::Approved);
    let taken = follower.paired().await;
    assert_eq!(
        taken
            .map(|pairing| pairing.id)
            .map_err(|status| status.code()),
        Ok("prg_p".to_owned()),
        "the program is never told there is no pairing that the cluster has approved"
    );
    assert_eq!(follower.taken.get(), 1);
}

#[tokio::test]
async fn a_pairing_this_node_has_not_seen_and_that_waits_is_waited_for() {
    let follower = Follower::new(Stands::Gone, Stands::Waiting);
    let taken = follower.paired().await;
    assert_eq!(
        taken
            .map(|pairing| pairing.id)
            .map_err(|status| status.code()),
        Ok("prg_p".to_owned())
    );
    assert_eq!(follower.taken.get(), 1);
}

#[tokio::test]
async fn a_pairing_the_cluster_does_not_have_is_answered_as_before_and_nothing_is_proposed() {
    let follower = Follower::new(Stands::Gone, Stands::Gone);
    let refused = follower.paired().await.expect_err("there is none");
    same(&refused, &no_such_pairing());
    assert_eq!(
        follower.taken.get(),
        0,
        "a made-up pairing writes nothing to the agreed changes"
    );
}

#[tokio::test]
async fn a_pairing_that_has_lasted_its_time_is_answered_as_before() {
    let taken = Cell::new(0);
    let refused = taken_once_approved(
        || std::future::ready(None),
        || std::future::ready(true),
        || {
            taken.set(taken.get() + 1);
            std::future::ready(Err(Status::internal("never asked")))
        },
    )
    .await
    .expect_err("it lasted its time");
    same(&refused, &no_such_pairing());
    assert_eq!(taken.get(), 0);
}
