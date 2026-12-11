//! The kinds of the agreed state that are held as tables, and the one
//! encoder that writes them back at their place in the agreed state.

use prost::Message;
use prost::encoding::{WireType, decode_key, encoded_len_varint, key_len};

use super::derived::Derived;
use super::listed::Listing;
use super::places::{Places, PoolPlaces};
use super::table::{Kind, NoIndexes, Table, Untaken, untallied};
use super::touched::{Rows, Touched};
use crate::proto;

/// The one list of the kinds held in [`Tables`], each by its field and its
/// holding. Taking a state in, writing it out, measuring it and working out
/// what is derived from its rows all go through this list, so a kind listed
/// is read, written and fed alike, and none can be held and left out of one.
macro_rules! held {
    ($($field:ident: $holding:ty),+ $(,)?; listed: $($listed:ident: $listing:ty),+ $(,)?) => {
        /// Every kind held as a table, and each kind held as a list.
        #[derive(Debug, Clone, Default, PartialEq)]
        pub struct Tables {
            $($field: $holding,)+
            $($listed: $listing,)+
        }

        impl Tables {
            /// Every kind held as a table, read from a whole agreed state
            /// written out, in the order it lists them.
            pub(super) fn read(whole: &[u8], touched: &mut Touched) -> Result<Self, Unreadable> {
                $(<$holding as Holding>::whole(touched);)+
                $(<$listing as Listings>::whole(touched);)+
                untallied(|| -> Result<Self, Unreadable> {
                    Ok(Self {
                        $($field: <$holding as Holding>::of(read::<<$holding as Holding>::Kind>(whole)?)?,)+
                        $($listed: gathered(<<$listing as Listings>::Kind as Listing>::FIELD, whole)?,)+
                    })
                })
            }

            /// Every kind taken in whole with none of its rows: the tables
            /// of an agreed state given without them.
            pub(super) fn none(touched: &mut Touched) -> Self {
                $(<$holding as Holding>::whole(touched);)+
                $(<$listing as Listings>::whole(touched);)+
                Self::default()
            }

            /// The fields held as tables, each with its rows as the agreed
            /// state writes them, by field number.
            fn fields(&self) -> Vec<(u32, Vec<u8>)> {
                let mut fields = Vec::new();
                $(fields.push(written(&self.$field));)+
                $(fields.push(written_listed(&self.$listed));)+
                fields.retain(|(_, bytes)| !bytes.is_empty());
                fields.sort_by_key(|(number, _)| *number);
                fields
            }

            /// How long the fields held as tables are, written.
            pub(super) fn encoded_len(&self) -> usize {
                0 $(+ length(&self.$field))+ $(+ length_listed(&self.$listed))+
            }

            /// What every kind's rows feed, worked out from all of them: a
            /// walk of every holding, made whenever a state is taken in and
            /// counted as none of the change it is taken in for.
            pub(super) fn derived(&self) -> Derived {
                untallied(|| {
                    let mut derived = Derived::default();
                    $(fed_by(&self.$field, &mut derived);)+
                    derived
                })
            }
        }
    };
}

held!(
    accounts: Table<Accounts>;
    listed:
    places: Places,
);

/// What holds a kind held as a list in [`Tables`]: made from the rows a
/// whole agreed state lists as they are read, never from a whole list of
/// them, and giving them back in position order.
pub trait Listings: Default + FromIterator<<Self::Kind as Listing>::Row> {
    type Kind: Listing;

    /// Every row, in position order.
    fn rows(&self) -> impl Iterator<Item = &<Self::Kind as Listing>::Row>;

    /// Notes the kind taken in whole.
    fn whole(touched: &mut Touched);
}

impl Listings for Places {
    type Kind = PoolPlaces;

    fn rows(&self) -> impl Iterator<Item = &proto::Segment> {
        self.listed().rows()
    }

    fn whole(touched: &mut Touched) {
        touched.places_whole();
    }
}

impl Tables {
    /// The pool's places.
    pub(super) fn places(&self) -> &Places {
        &self.places
    }

    /// The pool's places, for the state's own calls that write them.
    pub(super) fn places_mut(&mut self) -> &mut Places {
        &mut self.places
    }

    /// The tables with the pool's places `places` in place of their own.
    pub(super) fn with_places(self, places: Places) -> Self {
        Self { places, ..self }
    }
}

/// A kind whose writes feed what is derived from several kinds.
pub trait Feeds: Kind {
    /// Feeds what is derived from several kinds with one write of a row:
    /// its row before and after (`None` where there was none). Called by
    /// every write of the kind's holding, and with every row when a state is
    /// taken in. A kind that refers to nothing derived feeds nothing.
    fn feed(derived: &mut Derived, before: Option<&Self::Row>, after: Option<&Self::Row>) {
        let _ = (derived, before, after);
    }
}

/// What holds a kind's rows in [`Tables`]. A [`Table`] is one; any other
/// holding that is made from the rows a whole agreed state lists and gives
/// them back in the order they are written joins [`held!`]'s list the same
/// way, and is read, written and fed with every other.
pub trait Holding: Default {
    type Kind: Feeds;

    /// The holding of `rows`, as a whole agreed state lists them.
    fn of(rows: Vec<<Self::Kind as Kind>::Row>) -> Result<Self, Untaken>;

    /// Every row, in the order the agreed state writes them.
    fn rows(&self) -> impl Iterator<Item = &<Self::Kind as Kind>::Row>;

    /// Notes the kind taken in whole.
    fn whole(touched: &mut Touched);
}

impl<K: Held> Holding for Table<K> {
    type Kind = K;

    fn of(rows: Vec<K::Row>) -> Result<Self, Untaken> {
        Table::of(rows)
    }

    fn rows(&self) -> impl Iterator<Item = &K::Row> {
        self.ordered_rows()
    }

    fn whole(touched: &mut Touched) {
        touched.whole::<K>();
    }
}

/// A kind held in a [`Table`] in [`Tables`].
pub trait Held: Feeds {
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

impl Feeds for Accounts {
    #[cfg(test)]
    fn feed(derived: &mut Derived, before: Option<&Self::Row>, after: Option<&Self::Row>) {
        derived.directories.moved(
            before.map(|row| row.directory.clone()),
            after.map(|row| row.directory.clone()),
        );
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

/// A kind's rows as the agreed state writes them, each a record of its
/// field number, with that number.
fn written<H: Holding>(holding: &H) -> (u32, Vec<u8>) {
    let number = number(H::Kind::FIELD);
    let mut bytes = Vec::new();
    for row in holding.rows() {
        prost::encoding::message::encode(number, row, &mut bytes);
    }
    (number, bytes)
}

/// A list's rows as the agreed state writes them, in position order, with
/// the field's number.
pub(super) fn written_listed<L: Listings>(listed: &L) -> (u32, Vec<u8>) {
    let number = number(L::Kind::FIELD);
    let mut bytes = Vec::new();
    for row in listed.rows() {
        prost::encoding::message::encode(number, row, &mut bytes);
    }
    (number, bytes)
}

fn length_listed<L: Listings>(listed: &L) -> usize {
    let number = number(L::Kind::FIELD);
    listed
        .rows()
        .map(|row| {
            key_len(number) + encoded_len_varint(row.encoded_len() as u64) + row.encoded_len()
        })
        .sum()
}

fn length<H: Holding>(holding: &H) -> usize {
    let number = number(H::Kind::FIELD);
    holding
        .rows()
        .map(|row| {
            key_len(number) + encoded_len_varint(row.encoded_len() as u64) + row.encoded_len()
        })
        .sum()
}

/// Feeds `derived` with every row of `holding`, as a state taken in does.
fn fed_by<H: Holding>(holding: &H, derived: &mut Derived) {
    for row in holding.rows() {
        H::Kind::feed(derived, None, Some(row));
    }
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

/// The rows of one field in a whole agreed state written out, in the order
/// the state lists them, each read as it is reached: each a record of the
/// field's number. The first that does not read ends them.
struct Records<'a, R> {
    field: &'static str,
    number: u32,
    left: &'a [u8],
    row: std::marker::PhantomData<R>,
}

impl<'a, R> Records<'a, R> {
    fn of(field: &'static str, whole: &'a [u8]) -> Self {
        Self {
            field,
            number: number(field),
            left: whole,
            row: std::marker::PhantomData,
        }
    }

    fn failed(&mut self, unread: Unreadable) -> Option<Result<R, Unreadable>> {
        self.left = &[];
        Some(Err(unread))
    }
}

impl<R: Message + Default> Iterator for Records<'_, R> {
    type Item = Result<R, Unreadable>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.left.is_empty() {
            let (at, wire) = match decode_key(&mut self.left) {
                Ok(key) => key,
                Err(error) => return self.failed(error.into()),
            };
            match (at == self.number, wire) {
                (true, WireType::LengthDelimited) => {
                    return match R::decode_length_delimited(&mut self.left) {
                        Ok(row) => Some(Ok(row)),
                        Err(error) => self.failed(error.into()),
                    };
                }
                (true, wire) => {
                    let field = self.field;
                    return self.failed(Unreadable::Wire { field, wire });
                }
                (false, _) => {
                    if let Err(error) = skip(at, wire, &mut self.left) {
                        return self.failed(error.into());
                    }
                }
            }
        }
        None
    }
}

/// The rows of field `field` in a whole agreed state written out, gathered
/// into `H` as they are read, in the order the state lists them.
fn gathered<R: Message + Default, H: FromIterator<R>>(
    field: &'static str,
    whole: &[u8],
) -> Result<H, Unreadable> {
    let mut failed = None;
    let held = Records::of(field, whole)
        .map_while(|read| read.map_err(|unread| failed = Some(unread)).ok())
        .collect();
    match failed {
        Some(unread) => Err(unread),
        None => Ok(held),
    }
}

/// The rows of `K` in a whole agreed state written out, in the order it
/// lists them.
fn read<K: Kind>(whole: &[u8]) -> Result<Vec<K::Row>, Unreadable> {
    gathered(K::FIELD, whole)
}

impl Tables {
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
