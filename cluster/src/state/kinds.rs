//! The kinds of the agreed state that are held as tables, and the one
//! encoder that writes them back at their place in the agreed state.

use prost::Message;
use prost::encoding::{WireType, decode_key, decode_varint, encoded_len_varint, key_len};

#[cfg(any(test, feature = "counted"))]
use super::table::Cost;
use super::table::{Kind, NoIndexes, SameKey, Table};
use super::touched::Touched;
use crate::proto;

/// Every kind held as a table.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tables {
    accounts: Table<Accounts>,
}

/// A kind held in [`Tables`].
pub trait Held: Kind {
    fn table(tables: &Tables) -> &Table<Self>;
    fn table_mut(tables: &mut Tables) -> &mut Table<Self>;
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

    #[allow(
        deprecated,
        reason = "the kind's own list, taken in and given back whole"
    )]
    fn list(state: &mut proto::State) -> &mut Vec<proto::AcmeAccount> {
        &mut state.accounts
    }
}

impl Held for Accounts {
    fn table(tables: &Tables) -> &Table<Self> {
        &tables.accounts
    }

    fn table_mut(tables: &mut Tables) -> &mut Table<Self> {
        &mut tables.accounts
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

impl Tables {
    /// Takes every kind held as a table out of `state`, in list order.
    pub(super) fn taken(state: &mut proto::State, touched: &mut Touched) -> Result<Self, SameKey> {
        touched.whole::<Accounts>();
        Ok(Self {
            accounts: Table::of(std::mem::take(Accounts::list(state)))?,
        })
    }

    /// Gives every kind back to `state`, in blob order.
    pub(super) fn given(self, state: &mut proto::State) {
        *Accounts::list(state) = self.accounts.into_rows();
    }

    /// The fields held as tables, each with its rows as the agreed state
    /// writes them, by field number.
    fn fields(&self) -> Vec<(u32, Vec<u8>)> {
        let mut accounts = Vec::new();
        written(&self.accounts, &mut accounts);
        let mut fields = vec![(number(Accounts::FIELD), accounts)];
        fields.retain(|(_, bytes)| !bytes.is_empty());
        fields.sort_by_key(|(number, _)| *number);
        fields
    }

    /// What every table read and wrote since this was last asked.
    #[cfg(any(test, feature = "counted"))]
    pub(super) fn cost(&self) -> Cost {
        let tables = [self.accounts.cost()];
        tables.into_iter().fold(Cost::default(), |all, one| Cost {
            read: all.read + one.read,
            written: all.written + one.written,
            walks: all.walks + one.walks,
        })
    }

    /// How long the fields held as tables are, written.
    pub(super) fn encoded_len(&self) -> usize {
        length(&self.accounts)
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
            skip(wire, &mut left);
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

fn skip(wire: WireType, left: &mut &[u8]) {
    match wire {
        WireType::Varint => {
            decode_varint(left).expect("prost wrote the agreed state");
        }
        WireType::SixtyFourBit => *left = &left[8..],
        WireType::ThirtyTwoBit => *left = &left[4..],
        WireType::LengthDelimited => {
            let length = decode_varint(left).expect("prost wrote the agreed state") as usize;
            *left = &left[length..];
        }
        WireType::StartGroup | WireType::EndGroup => unreachable!("the agreed state has no groups"),
    }
}
