use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use prost::Message;

use super::table::{Index, Kind, Table};
use super::{Accounts, Rows, State};
use crate::proto;

fn account(issuer: &str, directory: &str, credential: u8) -> proto::AcmeAccount {
    proto::AcmeAccount {
        issuer: issuer.into(),
        directory: directory.into(),
        credentials: vec![credential],
    }
}

fn issuers<K: Kind<Row = proto::AcmeAccount>>(table: &Table<K>) -> Vec<String> {
    table.in_order().map(|row| row.issuer.clone()).collect()
}

/// Accounts again, with an index by directory: a kind to prove the indexes
/// on, declared as any kind declares them.
struct ByDirectoryKind;

impl Kind for ByDirectoryKind {
    const FIELD: &'static str = "accounts";
    type Key = String;
    type Row = proto::AcmeAccount;
    type Indexes = DirectoryIndexes;

    fn key(row: &proto::AcmeAccount) -> String {
        row.issuer.clone()
    }

    #[allow(deprecated, reason = "a kind for the tests of the indexes")]
    fn list(state: &mut proto::State) -> &mut Vec<proto::AcmeAccount> {
        &mut state.accounts
    }
}

crate::index!(ByDirectory on ByDirectoryKind: String = |row| {
    (!row.directory.is_empty()).then(|| row.directory.clone())
});
crate::indexes!(DirectoryIndexes for ByDirectoryKind { ByDirectory });

/// Accounts again, whose directory is unique.
struct UniqueKind;

impl Kind for UniqueKind {
    const FIELD: &'static str = "accounts";
    type Key = String;
    type Row = proto::AcmeAccount;
    type Indexes = UniqueIndexes;

    fn key(row: &proto::AcmeAccount) -> String {
        row.issuer.clone()
    }

    #[allow(deprecated, reason = "a kind for the tests of a unique index")]
    fn list(state: &mut proto::State) -> &mut Vec<proto::AcmeAccount> {
        &mut state.accounts
    }
}

crate::index!(unique UniqueDirectory on UniqueKind: String = |row| Some(row.directory.clone()));
crate::indexes!(UniqueIndexes for UniqueKind { ; unique UniqueDirectory });

#[test]
fn a_put_that_would_break_a_unique_index_is_refused_and_changes_nothing() {
    let mut table = Table::<UniqueKind>::default();
    table.put(account("a", "x", 1)).expect("the first");
    table
        .put(account("a", "x", 2))
        .expect("a row keeps its own value");
    let refused = table
        .put(account("b", "x", 3))
        .expect_err("b would hold x as well");
    assert_eq!(refused.index, "UniqueDirectory");
    assert_eq!(refused.holder, "\"a\"");
    assert_eq!(issuers(&table), ["a"], "nothing changed");
    assert_eq!(table.clone().into_rows()[0].credentials, [2]);
    table.put(account("b", "y", 3)).expect("another value");
    let same = Table::<UniqueKind>::of(vec![account("a", "x", 1), account("b", "x", 2)]);
    assert!(same.is_err(), "a state that breaks it is not taken in");
}

#[test]
fn a_put_keeps_a_row_s_place_a_delete_takes_it_out_and_a_new_row_goes_last() {
    let mut table = Table::<Accounts>::of(vec![
        account("a", "x", 1),
        account("b", "x", 1),
        account("c", "x", 1),
    ])
    .expect("three keys");
    assert_eq!(issuers(&table), ["a", "b", "c"], "taken in in list order");
    table.put(account("b", "y", 2)).expect("put");
    assert_eq!(
        issuers(&table),
        ["a", "b", "c"],
        "a put of a key held keeps its place"
    );
    assert_eq!(
        table.get(&"b".into()).map(|row| row.credentials.clone()),
        Some(vec![2])
    );
    table.delete(&"a".into());
    assert_eq!(issuers(&table), ["b", "c"], "a delete leaves no gap");
    table.put(account("a", "x", 3)).expect("put");
    assert_eq!(issuers(&table), ["b", "c", "a"], "a new row goes last");
    table.delete(&"b".into());
    table.put(account("b", "x", 4)).expect("put");
    assert_eq!(
        issuers(&table),
        ["c", "a", "b"],
        "delete then put of a key: last"
    );
    assert_eq!(table.into_rows().len(), 3);
}

#[test]
fn a_list_with_two_rows_of_one_key_is_refused_whole() {
    let refused = Table::<Accounts>::of(vec![account("a", "x", 1), account("a", "y", 2)]);
    let same = refused.expect_err("refused");
    assert_eq!(same.field, "accounts");
    let mut agreed = proto::State::default();
    *Accounts::list(&mut agreed) = vec![account("a", "x", 1), account("a", "y", 2)];
    assert!(
        State::taken(agreed).is_err(),
        "a state that lists them is refused, not halved"
    );
}

#[test]
fn every_index_agrees_with_a_scan_after_every_write() {
    let mut table = Table::<ByDirectoryKind>::default();
    let mut dice = 7u64;
    for step in 0..2_000u64 {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        let issuer = format!("i{}", dice % 40);
        match dice % 3 {
            0 => {
                table.delete(&issuer);
            }
            _ => {
                let directory = match dice % 7 {
                    0 => String::new(),
                    d => format!("d{d}"),
                };
                table
                    .put(account(&issuer, &directory, step as u8))
                    .expect("put");
            }
        }
        let mut scanned: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in table.scan(..) {
            for value in <ByDirectory as Index<ByDirectoryKind>>::values(row) {
                scanned.entry(value).or_default().push(row.issuer.clone());
            }
        }
        for issuers in scanned.values_mut() {
            issuers.sort();
        }
        let held: BTreeMap<String, Vec<String>> =
            table.entries::<ByDirectory>().into_iter().collect();
        assert_eq!(held, scanned, "step {step}: the index's entries and a scan");
        let found: Vec<String> = table
            .by::<ByDirectory>(..)
            .map(|row| row.issuer.clone())
            .collect();
        let expected: Vec<String> = scanned.values().flatten().cloned().collect();
        assert_eq!(found, expected, "step {step}: the rows found by the index");
        for (directory, issuers) in &scanned {
            assert_eq!(
                table.count::<ByDirectory>(directory),
                issuers.len() as u64,
                "step {step}: the counts of {directory}"
            );
        }
    }
}

#[test]
fn a_unique_index_finds_the_row_a_put_would_clash_with() {
    let mut table = Table::<UniqueKind>::default();
    table.put(account("a", "x", 1)).expect("put");
    assert_eq!(
        table
            .clashes::<UniqueDirectory>(&"b".into(), &account("b", "x", 2))
            .map(|row| row.issuer.clone()),
        Some(String::from("a"))
    );
    assert!(
        table
            .clashes::<UniqueDirectory>(&"a".into(), &account("a", "x", 2))
            .is_none(),
        "a row does not clash with itself"
    );
    assert!(
        table
            .clashes::<UniqueDirectory>(&"b".into(), &account("b", "y", 2))
            .is_none()
    );
}

#[test]
fn a_version_held_is_never_changed_by_later_writes() {
    let mut table = Table::<ByDirectoryKind>::default();
    for n in 0..100u8 {
        table
            .put(account(&format!("i{n}"), &format!("d{}", n % 5), n))
            .expect("put");
    }
    let held = table.clone();
    let before = held.clone().into_rows();
    for n in 0..1_000u32 {
        let issuer = format!("i{}", n % 150);
        match n % 4 {
            0 => {
                table.delete(&issuer);
            }
            _ => {
                table
                    .put(account(&issuer, &format!("d{}", n % 9), n as u8))
                    .expect("put");
            }
        }
    }
    assert_eq!(held.clone().into_rows(), before, "the rows, in order");
    assert_eq!(
        held.count::<ByDirectory>(&"d0".into()),
        20,
        "its indexes too"
    );
    assert_ne!(table, held);
}

#[test]
fn touched_says_whole_after_a_take_and_each_row_before_and_after_its_writes() {
    let mut agreed = proto::State::default();
    *Accounts::list(&mut agreed) = vec![account("a", "x", 1)];
    let mut state = State::taken(agreed).expect("taken");
    assert_eq!(state.take_touched().of::<Accounts>(), Some(&Rows::Whole));
    assert!(state.take_touched().is_empty(), "taken once");
    let Ok(_) = state.put::<Accounts>(account("a", "x", 2));
    let Ok(_) = state.put::<Accounts>(account("a", "x", 3));
    let Ok(_) = state.put::<Accounts>(account("b", "x", 4));
    state.delete::<Accounts>(&"b".into());
    state.delete::<Accounts>(&"nobody".into());
    let touched = state.take_touched();
    let Some(Rows::Changed(changed)) = touched.of::<Accounts>() else {
        panic!("accounts were written: {touched:?}");
    };
    assert_eq!(changed.len(), 2, "a and b, not a key never held");
    assert_eq!(
        changed["a"],
        (Some(account("a", "x", 1)), Some(account("a", "x", 3)))
    );
    assert_eq!(changed["b"], (None, None));
    assert!(
        state.clone().take_touched().is_empty(),
        "a copy carries none"
    );
}

#[test]
fn the_cost_counts_reads_writes_and_walks() {
    let mut table =
        Table::<Accounts>::of(vec![account("a", "x", 1), account("b", "x", 1)]).expect("taken");
    table.cost();
    table.get(&"a".into());
    table.put(account("c", "x", 1)).expect("put");
    table.delete(&"b".into());
    assert_eq!(
        table.cost(),
        super::Cost {
            read: 1,
            written: 2,
            walks: 0
        }
    );
    let _ = table.in_order().count();
    assert_eq!(table.cost().walks, 1, "every row, in order, is a walk");
    let _ = table.scan("a".to_string()..).take(1).count();
    assert_eq!(table.cost().read, 1, "a page of a scan reads what it gives");
}

/// An agreed state with something in the fields prost writes around the
/// accounts (it writes fields by number, not as the descriptor lists them:
/// own_names, 25, is declared before stores, 12).
fn agreed_with(accounts: Vec<proto::AcmeAccount>) -> proto::State {
    let mut agreed = proto::State {
        rules: 4,
        ..Default::default()
    };
    agreed.members.push(proto::Member::default());
    agreed.challenges.push(proto::Http01::default());
    agreed.volumes.push(proto::Volume::default());
    agreed.own_names.push(proto::OwnName::default());
    agreed.stores.push(proto::KeptStore::default());
    agreed.control_builds.insert("ctl-0".into(), "b".into());
    agreed.control_builds.insert("ctl-1".into(), "c".into());
    *Accounts::list(&mut agreed) = accounts;
    agreed
}

#[test]
fn the_state_is_written_byte_for_byte_as_prost_writes_it_whole() {
    for count in [0, 1, 3, 50] {
        let accounts: Vec<_> = (0..count)
            .map(|n| account(&format!("i{n}"), "https://x.example/d", n as u8))
            .collect();
        let agreed = agreed_with(accounts);
        let state = State::taken(agreed.clone()).expect("taken");
        let whole = state.whole();
        assert_eq!(whole, agreed, "{count}: given out whole as taken in");
        assert_eq!(
            state.encode(),
            whole.encode_to_vec(),
            "{count}: byte for byte"
        );
        assert_eq!(
            state.encode_to_vec(),
            state.encode(),
            "{count}: under prost's name"
        );
        assert_eq!(
            state.encoded_len(),
            state.encode().len(),
            "{count}: its length"
        );
        assert_eq!(
            proto::State::decode(state.encode().as_slice()).expect("decodes"),
            agreed,
            "{count}: decodes to the state"
        );
    }
}

/// The workspace's Rust sources, but for what cargo builds.
fn sources(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read") {
        let entry = entry.expect("an entry");
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().expect("a type").is_dir() {
            if !matches!(name.as_str(), "target" | ".git" | "node_modules") {
                sources(&path, into);
            }
        } else if name.ends_with(".rs") {
            into.push(path);
        }
    }
}

/// The fields of the agreed state held as tables: each kind's pull request
/// adds its own.
const HELD: &[&str] = &[Accounts::FIELD];

#[test]
fn a_kind_held_as_a_table_is_named_nowhere_but_in_its_own_kind() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the workspace");
    let mut files = Vec::new();
    sources(workspace, &mut files);
    let allowed = [
        "cluster/src/state/kinds.rs",
        "cluster/src/state/tests.rs",
        "cluster/protocol/build.rs",
    ];
    let mut named = Vec::new();
    for file in files {
        let relative = file.strip_prefix(workspace).expect("under it");
        if allowed.iter().any(|allowed| relative == Path::new(allowed)) {
            continue;
        }
        let text = std::fs::read_to_string(&file).expect("read");
        for (at, line) in text.lines().enumerate() {
            for field in HELD {
                let reads = line
                    .match_indices(&format!(".{field}"))
                    .any(|(start, found)| {
                        let after = line[start + found.len()..].chars().next();
                        !after.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '(')
                    });
                if reads {
                    named.push(format!("{}:{}: {line}", relative.display(), at + 1));
                }
            }
        }
    }
    assert!(
        named.is_empty(),
        "read outside its kind, where it is empty: {named:#?}"
    );
}

#[test]
fn a_change_s_touched_holds_its_own_writes_and_the_state_keeps_none_between_changes() {
    let made = |issuer: &str| proto::Change {
        change: Some(proto::change::Change::AcmeAccount(account(
            issuer,
            "https://x.example/d",
            1,
        ))),
    };
    let mut agreed = proto::State::default();
    *Accounts::list(&mut agreed) = vec![account("a", "x", 1)];
    let mut state = State::taken(agreed).expect("taken");
    let first = crate::apply::apply_noting(&mut state, made("b"));
    assert_eq!(
        first.touched.of::<Accounts>(),
        Some(&Rows::Whole),
        "the first change after a state taken in whole says so"
    );
    assert!(state.take_touched().is_empty(), "the state keeps none");
    let second = crate::apply::apply_noting(&mut state, made("c"));
    let Some(Rows::Changed(changed)) = second.touched.of::<Accounts>() else {
        panic!("the second change wrote accounts");
    };
    assert_eq!(
        changed.keys().collect::<Vec<_>>(),
        ["c"],
        "its own write alone"
    );
    assert!(state.take_touched().is_empty(), "the state keeps none");
}

#[test]
#[allow(
    deprecated,
    reason = "proves the shadowing methods write and read the state whole"
)]
fn prost_s_other_ways_reach_the_whole_state_not_the_bare_one() {
    let agreed = agreed_with(vec![account("a", "x", 1), account("b", "x", 2)]);
    let state = State::taken(agreed.clone()).expect("taken");
    let mut raw = Vec::new();
    state.encode_raw(&mut raw);
    assert_eq!(
        raw,
        agreed.encode_to_vec(),
        "encode_raw writes the tables too"
    );
    assert_eq!(
        state.encode_length_delimited_to_vec(),
        agreed.encode_length_delimited_to_vec()
    );
    let mut delimited = Vec::new();
    state
        .encode_length_delimited(&mut delimited)
        .expect("written");
    assert_eq!(delimited, agreed.encode_length_delimited_to_vec());
    let mut merged = State::default();
    merged
        .merge(agreed.encode_to_vec().as_slice())
        .expect("merged");
    assert_eq!(merged.whole(), agreed, "merge takes the tables in");
    let mut again = State::default();
    again
        .merge_length_delimited(agreed.encode_length_delimited_to_vec().as_slice())
        .expect("merged");
    assert_eq!(again.whole(), agreed);
    merged.clear();
    assert_eq!(
        merged.whole(),
        proto::State::default(),
        "clear empties the tables too"
    );
}

#[test]
fn by_in_order_gives_the_rows_under_an_index_in_blob_order() {
    let mut table = Table::<ByDirectoryKind>::default();
    for issuer in ["z", "m", "a"] {
        table.put(account(issuer, "x", 1)).expect("put");
    }
    table.put(account("q", "y", 1)).expect("put");
    let by_key: Vec<String> = table
        .by::<ByDirectory>(String::from("x")..=String::from("x"))
        .map(|row| row.issuer.clone())
        .collect();
    assert_eq!(by_key, ["a", "m", "z"], "by gives key order");
    let in_order: Vec<String> = table
        .by_in_order::<ByDirectory>(String::from("x")..=String::from("x"))
        .map(|row| row.issuer.clone())
        .collect();
    assert_eq!(
        in_order,
        ["z", "m", "a"],
        "by_in_order gives the order they were put in"
    );
}

fn issuers_of<'a>(rows: impl IntoIterator<Item = &'a proto::AcmeAccount>) -> Vec<String> {
    rows.into_iter().map(|row| row.issuer.clone()).collect()
}

#[test]
fn on_and_from_give_a_value_s_rows_and_a_range_from_a_value_on() {
    let mut table = Table::<ByDirectoryKind>::default();
    for (issuer, directory) in [("b", "x"), ("a", "x"), ("c", "y"), ("d", "z")] {
        table.put(account(issuer, directory, 1)).expect("put");
    }
    assert_eq!(issuers_of(table.on::<ByDirectory>(&"x".into())), ["a", "b"]);
    assert_eq!(
        issuers_of(table.on::<ByDirectory>(&"w".into())),
        Vec::<String>::new()
    );
    assert_eq!(
        issuers_of(table.from::<ByDirectory>("y".into())),
        ["c", "d"],
        "from a value on, in value then key order"
    );
    assert_eq!(table.count::<ByDirectory>(&"x".into()), 2);
}

#[test]
fn a_page_after_a_cursor_skips_and_repeats_nothing_that_did_not_change() {
    let mut table = Table::<ByDirectoryKind>::default();
    for n in 0..10u8 {
        table
            .put(account(&format!("i{n}"), &format!("d{}", n % 3), n))
            .expect("put");
    }
    let first = issuers_of(table.after::<ByDirectory>((&String::new(), &String::new()), 4));
    assert_eq!(first, ["i0", "i3", "i6", "i9"], "d0's rows, in key order");
    let cursor = (String::from("d0"), String::from("i9"));
    table.delete(&"i9".into());
    table
        .put(account("i3", "d2", 3))
        .expect("moved on, past the cursor");
    table
        .put(account("i4", "d0", 4))
        .expect("moved back, before the cursor");
    let second = issuers_of(table.after::<ByDirectory>((&cursor.0, &cursor.1), 4));
    assert_eq!(
        second,
        ["i1", "i7", "i2", "i3"],
        "the cursor's row gone: the page starts where it stood; i3 moved after it and is given again; i4 moved before it and is not"
    );
    let all_after: Vec<String> =
        issuers_of(table.after::<ByDirectory>((&cursor.0, &cursor.1), 100));
    for unchanged in ["i1", "i7", "i2", "i5", "i8"] {
        assert_eq!(
            all_after
                .iter()
                .filter(|issuer| *issuer == unchanged)
                .count(),
            1,
            "{unchanged}, which did not change, is given once"
        );
    }
}

#[test]
fn the_cost_of_a_call_says_what_it_read_and_whether_it_walked() {
    let mut agreed = proto::State::default();
    *Accounts::list(&mut agreed) = (0..50u8)
        .map(|n| account(&format!("i{n}"), "x", n))
        .collect();
    let state = State::taken(agreed).expect("taken");
    let copy = state.clone();
    let looked = state.cost_of(|| {
        let _ = copy.table::<Accounts>().get(&"i7".into());
    });
    assert!(
        looked.fits(1, 0),
        "one get through a copy is counted: {looked:?}"
    );
    let walked = state.cost_of(|| {
        let _ = copy.table::<Accounts>().in_order().count();
    });
    assert!(
        !walked.fits(100, 0),
        "a walk does not fit no walks: {walked:?}"
    );
}

mod allocations {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    use super::{Kind, Table, account, proto};

    thread_local! {
        static COUNTING: Cell<bool> = const { Cell::new(false) };
        static COUNTED: Cell<u64> = const { Cell::new(0) };
    }

    struct Counting;

    // SAFETY: every call is passed on to the system allocator unchanged; the
    // count is a thread-local cell, which allocates nothing.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if COUNTING.with(Cell::get) {
                COUNTED.with(|counted| counted.set(counted.get() + 1));
            }
            // SAFETY: as the caller asked of this allocator.
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            // SAFETY: as the caller asked of this allocator.
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    fn counted(call: impl FnOnce()) -> u64 {
        COUNTED.with(|counted| counted.set(0));
        COUNTING.with(|counting| counting.set(true));
        call();
        COUNTING.with(|counting| counting.set(false));
        COUNTED.with(Cell::get)
    }

    macro_rules! accounts_kind {
        ($kind:ident, $indexes:ident) => {
            struct $kind;

            impl Kind for $kind {
                const FIELD: &'static str = "accounts";
                type Key = String;
                type Row = proto::AcmeAccount;
                type Indexes = $indexes;

                fn key(row: &proto::AcmeAccount) -> String {
                    row.issuer.clone()
                }

                #[allow(deprecated, reason = "a kind for the count of allocations")]
                fn list(state: &mut proto::State) -> &mut Vec<proto::AcmeAccount> {
                    &mut state.accounts
                }
            }
        };
    }

    accounts_kind!(OptionKind, OptionIndexes);
    crate::index!(ODirectory on OptionKind: String = |row| Some(row.directory.clone()));
    crate::index!(OCredential on OptionKind: u8 = |row| row.credentials.first().copied());
    crate::index!(OLength on OptionKind: usize = |row| Some(row.issuer.len()));
    crate::indexes!(OptionIndexes for OptionKind { ODirectory, OCredential, OLength });

    accounts_kind!(VecKind, VecIndexes);
    crate::index!(VDirectory on VecKind: String = |row| vec![row.directory.clone()]);
    crate::index!(VCredential on VecKind: u8 = |row| row.credentials.first().copied().into_iter().collect::<Vec<_>>());
    crate::index!(VLength on VecKind: usize = |row| vec![row.issuer.len()]);
    crate::indexes!(VecIndexes for VecKind { VDirectory, VCredential, VLength });

    #[test]
    fn a_put_builds_nothing_for_its_values_beyond_the_values_and_the_maps() {
        let rows: Vec<proto::AcmeAccount> = (0..200u8)
            .map(|n| account(&format!("i{n:03}"), &format!("d{}", n % 7), n))
            .collect();
        let mut by_option = Table::<OptionKind>::default();
        let mut by_vec = Table::<VecKind>::default();
        let option = counted(|| {
            for row in rows.clone() {
                let _ = by_option.put(row);
            }
        });
        let vec = counted(|| {
            for row in rows.clone() {
                let _ = by_vec.put(row);
            }
        });
        assert_eq!(
            vec - option,
            3 * 200,
            "declared with Vecs, each put builds one Vec per index; declared with Options, none ({option} against {vec})"
        );
    }
}
