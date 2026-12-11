//! The kinds of the agreed state that are held as tables, and the one
//! encoder that writes them back at their place in the agreed state.

use prost::Message;
use prost::encoding::{WireType, decode_key, encoded_len_varint, key_len};

use super::table::{Kind, NoIndexes, Table, Untaken};
use super::hosts_secrets_regions::{Certificates, Credentials, Hosts, Keys, Stores, Zones};
use super::touched::{Rows, Touched};
use crate::proto;

/// Every kind held as a table.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tables {
    hosts: Table<Hosts>,
    zones: Table<Zones>,
    certificates: Table<Certificates>,
    stores: Table<Stores>,
    keys: Table<Keys>,
    accounts: Table<Accounts>,
    credentials: Table<Credentials>,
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

impl Held for Hosts {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.hosts
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.hosts
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.hosts()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.hosts_mut()
    }
}

impl Held for Zones {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.zones
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.zones
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.zones()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.zones_mut()
    }
}

impl Held for Certificates {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.certificates
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.certificates
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.certificates()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.certificates_mut()
    }
}

impl Held for Stores {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.stores
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.stores
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.stores()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.stores_mut()
    }
}

impl Held for Keys {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.keys
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.keys
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.keys()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.keys_mut()
    }
}

impl Held for Credentials {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.credentials
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.credentials
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.credentials()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.credentials_mut()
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
        touched.whole::<Hosts>();
        touched.whole::<Zones>();
        touched.whole::<Certificates>();
        touched.whole::<Stores>();
        touched.whole::<Keys>();
        touched.whole::<Accounts>();
        touched.whole::<Credentials>();
        Ok(Self {
            hosts: Table::of(read::<Hosts>(whole)?)?,
            zones: Table::of(read::<Zones>(whole)?)?,
            certificates: Table::of(read::<Certificates>(whole)?)?,
            stores: Table::of(read::<Stores>(whole)?)?,
            keys: Table::of(read::<Keys>(whole)?)?,
            accounts: Table::of(read::<Accounts>(whole)?)?,
            credentials: Table::of(read::<Credentials>(whole)?)?,
        })
    }

    /// Every kind taken in whole with none of its rows: the tables of an
    /// agreed state given without them.
    pub(super) fn none(touched: &mut Touched) -> Self {
        touched.whole::<Hosts>();
        touched.whole::<Zones>();
        touched.whole::<Certificates>();
        touched.whole::<Stores>();
        touched.whole::<Keys>();
        touched.whole::<Accounts>();
        touched.whole::<Credentials>();
        Self::default()
    }

    /// The fields held as tables, each with its rows as the agreed state
    /// writes them, by field number.
    fn fields(&self) -> Vec<(u32, Vec<u8>)> {
        let mut hosts = Vec::new();
        written(&self.hosts, &mut hosts);
        let mut zones = Vec::new();
        written(&self.zones, &mut zones);
        let mut certificates = Vec::new();
        written(&self.certificates, &mut certificates);
        let mut stores = Vec::new();
        written(&self.stores, &mut stores);
        let mut keys = Vec::new();
        written(&self.keys, &mut keys);
        let mut accounts = Vec::new();
        written(&self.accounts, &mut accounts);
        let mut credentials = Vec::new();
        written(&self.credentials, &mut credentials);
        let mut fields = vec![
            (number(Hosts::FIELD), hosts),
            (number(Zones::FIELD), zones),
            (number(Certificates::FIELD), certificates),
            (number(Stores::FIELD), stores),
            (number(Keys::FIELD), keys),
            (number(Accounts::FIELD), accounts),
            (number(Credentials::FIELD), credentials),
        ];
        fields.retain(|(_, bytes)| !bytes.is_empty());
        fields.sort_by_key(|(number, _)| *number);
        fields
    }

    /// How long the fields held as tables are, written.
    pub(super) fn encoded_len(&self) -> usize {
        length(&self.hosts)
            + length(&self.zones)
            + length(&self.certificates)
            + length(&self.stores)
            + length(&self.keys)
            + length(&self.accounts)
            + length(&self.credentials)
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
