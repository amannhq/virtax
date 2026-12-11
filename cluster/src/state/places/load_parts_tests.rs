use std::time::Instant;

use super::{Firsts, PlaceIndexes, PoolPlaces};
use crate::proto;
use crate::state::listed::{Beside, Listed, Listing};
use crate::state::table::Indexes;
use crate::state::{Feeds, Field, State};

struct Bare;
impl Field for Bare {
    const FIELD: &'static str = "segments";
    type Key = u64;
    type Row = proto::Segment;
}
impl Feeds for Bare {}
impl Listing for Bare {
    type Beside = ();
    type Indexes = crate::state::NoIndexes;
}

#[test]
#[ignore = "a local measurement"]
fn load_parts() {
    let bytes = std::fs::read("/tmp/load-peak-235x400.state").expect("read");
    let at = Instant::now();
    let whole = State::decode(&bytes).expect("read");
    println!("PART whole decode {:?}", at.elapsed());
    drop(whole);
    let at = Instant::now();
    let rest = <proto::State as prost::Message>::decode(bytes.as_slice()).expect("rest");
    println!("PART the rest, places skipped {:?}", at.elapsed());
    drop(rest);
    let at = Instant::now();
    let count = crate::state::kinds::read::<PoolPlaces>(&bytes).map(|row| row.expect("row")).count();
    println!("PART rows decoded and dropped ({count}) {:?}", at.elapsed());
    let at = Instant::now();
    let bare: Listed<Bare> = crate::state::kinds::read::<Bare>(&bytes).map(|row| row.expect("row")).collect();
    println!("PART rows decoded into chunks {:?}", at.elapsed());
    let rows: Vec<proto::Segment> = bare.rows().cloned().collect();
    let at = Instant::now();
    let mut gathering = <Firsts as Beside<proto::Segment>>::Gathering::default();
    for (position, row) in (0..).zip(&rows) {
        <Firsts as Beside<proto::Segment>>::gather(&mut gathering, row, position);
    }
    let firsts = <Firsts as Beside<proto::Segment>>::gathered(gathering);
    println!("PART first positions gathered {:?}", at.elapsed());
    drop(firsts);
    let at = Instant::now();
    let indexes = PlaceIndexes::of(|| (0..).zip(rows.iter()));
    println!("PART indexes built in one go {:?}", at.elapsed());
    drop(indexes);
    let held = State::decode(&bytes).expect("read");
    let at = Instant::now();
    let derived = held.tables.derived();
    println!("PART derived fed by every row {:?}", at.elapsed());
    std::hint::black_box((derived, rows));
}
