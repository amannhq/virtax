//! The kinds by which people and programs reach the cluster and its names
//! are proved and served: the sessions people signed in with, the sign-ins
//! and pairings under way, the HTTP challenges of certificates being proved,
//! and the cluster's own names.

use super::kinds::Feeds;
use super::table::{Field, Kind, NoIndexes, Table};
use crate::proto;

/// The names the cluster's own programs are served under, by hostname: a
/// change of them takes every one out and puts the new ones in its order
/// (`apply::public::set_own_names`).
pub struct OwnNames;

crate::index!(
    /// An own name by the certificate it is served with.
    pub OwnNameByCertificate on OwnNames: String = |own: &proto::OwnName| Some(
        own.certificate.clone()
    )
);
crate::indexes!(pub OwnNameIndexes for OwnNames { OwnNameByCertificate });

impl Field for OwnNames {
    const FIELD: &'static str = "own_names";
    type Key = String;
    type Row = proto::OwnName;
}

impl Kind for OwnNames {
    type Indexes = OwnNameIndexes;

    fn key(row: &proto::OwnName) -> String {
        row.hostname.clone()
    }
}

/// Refers to nothing derived from several kinds.
impl Feeds for OwnNames {}

/// The HTTP challenges of certificates being proved, by token: a proof puts
/// each of its challenges last, taking out any of its token, and a
/// certificate proved or removed takes out all of its own
/// (`apply::public`).
pub struct Challenges;

crate::index!(
    /// A challenge by the certificate it proves.
    pub ChallengeByCertificate on Challenges: String = |challenge: &proto::Http01| Some(
        challenge.certificate.clone()
    )
);
crate::indexes!(pub ChallengeIndexes for Challenges { ChallengeByCertificate });

impl Field for Challenges {
    const FIELD: &'static str = "challenges";
    type Key = String;
    type Row = proto::Http01;
}

impl Kind for Challenges {
    type Indexes = ChallengeIndexes;

    fn key(row: &proto::Http01) -> String {
        row.token.clone()
    }
}

/// Refers to nothing derived from several kinds.
impl Feeds for Challenges {}

/// The sessions people signed in with, by the hash of their token: a start
/// puts its session last, taking out any of its hash, so the newest session
/// of a person is the last of theirs (`apply::start_session`).
pub struct Sessions;

crate::index!(
    /// A session by the id of its person: the last of a person's sessions in
    /// blob order ([`Table::by_in_order`]) is the newest one started.
    pub SessionByPerson on Sessions: String = |session: &proto::KeptSession| session
        .person
        .as_ref()
        .map(|person| person.id.clone())
);
crate::indexes!(pub SessionIndexes for Sessions { SessionByPerson, SessionByUntil });

impl Field for Sessions {
    const FIELD: &'static str = "sessions";
    type Key = Vec<u8>;
    type Row = proto::KeptSession;
}

impl Kind for Sessions {
    type Indexes = SessionIndexes;

    fn key(row: &proto::KeptSession) -> Vec<u8> {
        row.hash.clone()
    }
}

impl Table<Sessions> {
    /// The newest session of `person`: the last of theirs in blob order, as
    /// a start puts its session last. Reads that person's sessions alone.
    pub fn newest_of(&self, person: &str) -> Option<&proto::KeptSession> {
        let person = person.to_owned();
        self.by_in_order::<SessionByPerson>(person.clone()..=person)
            .last()
    }
}

/// Refers to nothing derived from several kinds.
impl Feeds for Sessions {}

crate::index!(
    /// A session by when it ends; one that names no end never ends, and is
    /// in no entry.
    pub SessionByUntil on Sessions: Until = |session: &proto::KeptSession| session
        .until
        .as_ref()
        .map(|until| Until::of(Some(until)))
);

/// The people who signed in, by id, each with the name and email of their
/// latest sign-in: written at each sign-in from the fifth rules, and filled
/// at the raise from the newest session of each.
pub struct People;

impl Field for People {
    const FIELD: &'static str = "people";
    type Key = String;
    type Row = proto::Person;
}

impl Kind for People {
    type Indexes = NoIndexes;

    fn key(row: &proto::Person) -> String {
        row.id.clone()
    }
}

/// Refers to nothing derived from several kinds.
impl Feeds for People {}

/// At the raise to the fifth rules: each person as their newest session
/// names them, the sessions read in the order they stand in, so the last
/// of a person's is the one kept.
pub(crate) fn people_of_sessions(state: &mut super::State) {
    let people: Vec<proto::Person> = state
        .table::<Sessions>()
        .in_order()
        .filter_map(|session| session.person.clone())
        .collect();
    for person in people {
        let Ok(_) = state.put::<People>(person);
    }
}

/// The sign-ins under way, by id: a begin puts its attempt last, taking out
/// any of its id; each waiting change first takes out those whose time is
/// up (`apply::waiting`).
pub struct Attempts;

/// When a waiting row is forgotten, as seconds and nanoseconds, ordered so
/// that a row with no time comes before every time: any waiting change
/// forgets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Until(Option<(i64, i32)>);

impl Until {
    pub fn of(time: Option<&prost_types::Timestamp>) -> Self {
        Self(time.map(|time| (time.seconds, time.nanos)))
    }
}

crate::index!(
    /// A sign-in by when it is forgotten.
    pub AttemptByUntil on Attempts: Until = |attempt: &proto::SignInAttempt| Some(
        Until::of(attempt.until.as_ref())
    )
);
crate::indexes!(pub AttemptIndexes for Attempts { AttemptByUntil });

impl Field for Attempts {
    const FIELD: &'static str = "attempts";
    type Key = String;
    type Row = proto::SignInAttempt;
}

impl Kind for Attempts {
    type Indexes = AttemptIndexes;

    fn key(row: &proto::SignInAttempt) -> String {
        row.id.clone()
    }
}

/// Refers to nothing derived from several kinds.
impl Feeds for Attempts {}

/// The pairings of a program with a person, by id, each with a code no other
/// pairing has: a pair puts its pairing last, an approval writes it in
/// place, and each waiting change first takes out those whose time is up
/// (`apply::waiting`).
pub struct Pairings;

crate::index!(
    /// A pairing by its code, which no two pairings share.
    pub unique PairingByCode on Pairings: String = |pairing: &proto::WaitingPairing| Some(
        pairing.code.clone()
    )
);
crate::index!(
    /// A pairing by when it is forgotten.
    pub PairingByUntil on Pairings: Until = |pairing: &proto::WaitingPairing| Some(
        Until::of(pairing.until.as_ref())
    )
);
crate::indexes!(pub PairingIndexes for Pairings { PairingByUntil; unique PairingByCode });

impl Field for Pairings {
    const FIELD: &'static str = "pairings";
    type Key = String;
    type Row = proto::WaitingPairing;
}

impl Kind for Pairings {
    type Indexes = PairingIndexes;

    fn key(row: &proto::WaitingPairing) -> String {
        row.id.clone()
    }
}

/// Refers to nothing derived from several kinds.
impl Feeds for Pairings {}
