//! The kinds of the agreed state that are held as tables, and the one
//! encoder that writes them back at their place in the agreed state.

use prost::Message;
use prost::encoding::{WireType, decode_key, encoded_len_varint, key_len};

use super::table::{Kind, NoIndexes, Table, Untaken};
use super::touched::{Rows, Touched};
use super::volumes::{Layers, Volumes};
use crate::proto;

/// Every kind held as a table.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tables {
    volumes: Table<Volumes>,
    layers: Table<Layers>,
    accounts: Table<Accounts>,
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


impl Held for Volumes {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.volumes
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.volumes
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.volumes()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.volumes_mut()
    }
}

impl Held for Layers {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.layers
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.layers
    }

    fn touched(touched: &Touched) -> &Option<Rows<Self>> {
        touched.layers()
    }

    fn touched_mut(touched: &mut Touched) -> &mut Option<Rows<Self>> {
        touched.layers_mut()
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
        touched.whole::<Volumes>();
        touched.whole::<Layers>();
        touched.whole::<Accounts>();
        Ok(Self {
            volumes: Table::of(read::<Volumes>(whole)?)?,
            layers: Table::of(read::<Layers>(whole)?)?,
            accounts: Table::of(read::<Accounts>(whole)?)?,
        })
    }

    /// Every kind taken in whole with none of its rows: the tables of an
    /// agreed state given without them.
    pub(super) fn none(touched: &mut Touched) -> Self {
        touched.whole::<Volumes>();
        touched.whole::<Layers>();
        touched.whole::<Accounts>();
        Self::default()
    }

    /// The fields held as tables, each with its rows as the agreed state
    /// writes them, by field number.
    fn fields(&self) -> Vec<(u32, Vec<u8>)> {
        let mut volumes = Vec::new();
        written(&self.volumes, &mut volumes);
        let mut layers = Vec::new();
        written(&self.layers, &mut layers);
        let mut accounts = Vec::new();
        written(&self.accounts, &mut accounts);
        let mut fields = vec![
            (number(Volumes::FIELD), volumes),
            (number(Layers::FIELD), layers),
            (number(Accounts::FIELD), accounts),
        ];
        fields.retain(|(_, bytes)| !bytes.is_empty());
        fields.sort_by_key(|(number, _)| *number);
        fields
    }

    /// How long the fields held as tables are, written.
    pub(super) fn encoded_len(&self) -> usize {
        length(&self.volumes) + length(&self.layers) + length(&self.accounts)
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
