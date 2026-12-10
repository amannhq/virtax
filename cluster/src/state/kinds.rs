//! The kinds of the agreed state that are held as tables, and the one
//! encoder that writes them back at their place in the agreed state.

use prost::Message;
use prost::encoding::{WireType, decode_key, encoded_len_varint, key_len};

use super::table::{Kind, NoIndexes, Table, Untaken};
use super::touched::{Rows, Touched};
use crate::proto;

/// Every kind held as a table.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tables {
    accounts: Table<Accounts>,
    sessions: Table<Sessions>,
    attempts: Table<Attempts>,
    pairings: Table<Pairings>,
    challenges: Table<Challenges>,
    own_names: Table<OwnNames>,
}

/// A kind held in [`Tables`].
pub trait Held: Kind {
    fn table(tables: &Tables) -> &Table<Self>;
    fn table_mut(tables: &mut Tables) -> &mut Table<Self>;
    fn touched(touched: &Touched) -> &Option<Rows<Self>>;
    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>>;
}

/// The ACME accounts, one per issuer: the one write puts an issuer's
/// account last, taking out any it had (`apply::public::acme_account`).
pub struct Accounts;

impl Kind for Accounts {
    const FIELD: &'static str = "accounts";
    type Key = String;
    type Row = proto::AcmeAccount;
    type Indexes = NoIndexes;

    fn key(row: &proto::AcmeAccount) -> String {
        row.issuer.clone()
    }
}

impl Held for Accounts {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.accounts
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.accounts
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.accounts()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.accounts_mut()
    }
}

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
crate::indexes!(pub SessionIndexes for Sessions { SessionByPerson });

impl Kind for Sessions {
    const FIELD: &'static str = "sessions";
    type Key = Vec<u8>;
    type Row = proto::KeptSession;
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

impl Held for Sessions {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.sessions
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.sessions
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.sessions()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.sessions_mut()
    }
}

/// The sign-ins under way, by id: a begin puts its attempt last, taking out
/// any of its id; each waiting change first takes out those whose time is
/// up (`apply::waiting`).
pub struct Attempts;

impl Kind for Attempts {
    const FIELD: &'static str = "attempts";
    type Key = String;
    type Row = proto::SignInAttempt;
    type Indexes = NoIndexes;

    fn key(row: &proto::SignInAttempt) -> String {
        row.id.clone()
    }
}

impl Held for Attempts {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.attempts
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.attempts
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.attempts()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.attempts_mut()
    }
}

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
crate::indexes!(pub PairingIndexes for Pairings { ; unique PairingByCode });

impl Kind for Pairings {
    const FIELD: &'static str = "pairings";
    type Key = String;
    type Row = proto::WaitingPairing;
    type Indexes = PairingIndexes;

    fn key(row: &proto::WaitingPairing) -> String {
        row.id.clone()
    }
}

impl Held for Pairings {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.pairings
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.pairings
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.pairings()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.pairings_mut()
    }
}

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

impl Kind for Challenges {
    const FIELD: &'static str = "challenges";
    type Key = String;
    type Row = proto::Http01;
    type Indexes = ChallengeIndexes;

    fn key(row: &proto::Http01) -> String {
        row.token.clone()
    }
}

impl Held for Challenges {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.challenges
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.challenges
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.challenges()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.challenges_mut()
    }
}

/// The names the cluster's own programs are served under, by hostname: a
/// change of them takes every one out and puts the new ones in its order
/// (`apply::public::set_own_names`).
pub struct OwnNames;

impl Kind for OwnNames {
    const FIELD: &'static str = "own_names";
    type Key = String;
    type Row = proto::OwnName;
    type Indexes = NoIndexes;

    fn key(row: &proto::OwnName) -> String {
        row.hostname.clone()
    }
}

impl Held for OwnNames {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.own_names
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.own_names
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.own_names()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.own_names_mut()
    }
}

/// The field number of `field` in the agreed state, as its descriptor
/// declares it.
fn number(field: &str) -> u32 {
    proto::STATE_FIELDS
        .iter()
        .find(|(name, _)| *name == field)
        .map(|(_, number)| *number)
        .unwrap_or_else(|| panic!("the agreed state has no field {field}"))
}

/// A kind's rows as the agreed state writes them: each a field `number`.
fn written<K: Kind>(table: &Table<K>, into: &mut Vec<u8>) {
    let number = number(K::FIELD);
    for row in table.ordered_rows() {
        prost::encoding::message::encode(number, row, into);
    }
}

fn length<K: Kind>(table: &Table<K>) -> usize {
    let number = number(K::FIELD);
    table
        .ordered_rows()
        .map(|row| {
            key_len(number) + encoded_len_varint(row.encoded_len() as u64) + row.encoded_len()
        })
        .sum()
}

/// Why a whole agreed state written out cannot be taken in.
#[derive(Debug, thiserror::Error)]
pub enum Unreadable {
    #[error("the state cannot be read: {0}")]
    Bytes(#[from] prost::DecodeError),
    #[error("the state lists rows no table holds: {0}")]
    Rows(#[from] Untaken),
    #[error("the state cannot be read: its field {field} is written as {wire:?}, not as records")]
    Wire { field: &'static str, wire: WireType },
}

/// The rows of `K` in a whole agreed state written out, in the order it
/// lists them: each a record of the kind's field number.
fn read<K: Kind>(whole: &[u8]) -> Result<Vec<K::Row>, Unreadable> {
    let number = number(K::FIELD);
    let mut rows = Vec::new();
    let mut left = whole;
    while !left.is_empty() {
        let (field, wire) = decode_key(&mut left)?;
        match (field == number, wire) {
            (true, WireType::LengthDelimited) => {
                rows.push(K::Row::decode_length_delimited(&mut left)?);
            }
            (true, wire) => {
                return Err(Unreadable::Wire {
                    field: K::FIELD,
                    wire,
                });
            }
            (false, _) => skip(field, wire, &mut left)?,
        }
    }
    Ok(rows)
}

impl Tables {
    /// Every kind held as a table, read from a whole agreed state written
    /// out, in the order it lists them.
    pub(super) fn read(whole: &[u8], touched: &mut Touched) -> Result<Self, Unreadable> {
        touched.whole::<Accounts>();
        touched.whole::<Sessions>();
        touched.whole::<Attempts>();
        touched.whole::<Pairings>();
        touched.whole::<Challenges>();
        touched.whole::<OwnNames>();
        Ok(Self {
            accounts: Table::of(read::<Accounts>(whole)?)?,
            sessions: Table::of(read::<Sessions>(whole)?)?,
            attempts: Table::of(read::<Attempts>(whole)?)?,
            pairings: Table::of(read::<Pairings>(whole)?)?,
            challenges: Table::of(read::<Challenges>(whole)?)?,
            own_names: Table::of(read::<OwnNames>(whole)?)?,
        })
    }

    /// Every kind taken in whole with none of its rows: the tables of an
    /// agreed state given without them.
    pub(super) fn none(touched: &mut Touched) -> Self {
        touched.whole::<Accounts>();
        touched.whole::<Sessions>();
        touched.whole::<Attempts>();
        touched.whole::<Pairings>();
        touched.whole::<Challenges>();
        touched.whole::<OwnNames>();
        Self::default()
    }

    /// The fields held as tables, each with its rows as the agreed state
    /// writes them, by field number.
    fn fields(&self) -> Vec<(u32, Vec<u8>)> {
        let mut accounts = Vec::new();
        written(&self.accounts, &mut accounts);
        let mut sessions = Vec::new();
        written(&self.sessions, &mut sessions);
        let mut attempts = Vec::new();
        written(&self.attempts, &mut attempts);
        let mut pairings = Vec::new();
        written(&self.pairings, &mut pairings);
        let mut challenges = Vec::new();
        written(&self.challenges, &mut challenges);
        let mut own_names = Vec::new();
        written(&self.own_names, &mut own_names);
        let mut fields = vec![
            (number(Accounts::FIELD), accounts),
            (number(Sessions::FIELD), sessions),
            (number(Attempts::FIELD), attempts),
            (number(Pairings::FIELD), pairings),
            (number(Challenges::FIELD), challenges),
            (number(OwnNames::FIELD), own_names),
        ];
        fields.retain(|(_, bytes)| !bytes.is_empty());
        fields.sort_by_key(|(number, _)| *number);
        fields
    }

    /// How long the fields held as tables are, written.
    pub(super) fn encoded_len(&self) -> usize {
        length(&self.accounts)
            + length(&self.sessions)
            + length(&self.attempts)
            + length(&self.pairings)
            + length(&self.challenges)
            + length(&self.own_names)
    }

    /// The agreed state written whole: `rest` (the agreed state without the
    /// kinds held as tables) as prost writes it, with each kind's rows put
    /// at its place by field number, where prost would have written them.
    pub(super) fn encoded(&self, rest: &proto::State) -> Vec<u8> {
        let rest = rest.encode_to_vec();
        let mut fields = self.fields().into_iter().peekable();
        if fields.peek().is_none() {
            return rest;
        }
        let mut whole = Vec::with_capacity(rest.len() + self.encoded_len());
        let mut left = rest.as_slice();
        while !left.is_empty() {
            let start = rest.len() - left.len();
            let (number, wire) = decode_key(&mut left).expect("prost wrote the agreed state");
            skip(number, wire, &mut left).expect("prost wrote the agreed state");
            let end = rest.len() - left.len();
            while let Some((_, bytes)) = fields.next_if(|(held, _)| *held < number) {
                whole.extend_from_slice(&bytes);
            }
            whole.extend_from_slice(&rest[start..end]);
        }
        for (_, bytes) in fields {
            whole.extend_from_slice(&bytes);
        }
        whole
    }
}

fn skip(number: u32, wire: WireType, left: &mut &[u8]) -> Result<(), prost::DecodeError> {
    prost::encoding::skip_field(
        wire,
        number,
        left,
        prost::encoding::DecodeContext::default(),
    )
}
