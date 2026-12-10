use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use prost::Message;

use super::table::{Counted, Counts, Entries, Has, Index, Indexes, Kind, Table};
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

/// Accounts again, with an index by directory, unique, and its counts: a
/// kind to prove the indexes on.
struct ByDirectoryKind;

struct ByDirectory;

impl Index<ByDirectoryKind> for ByDirectory {
    const NAME: &'static str = "by directory";
    const UNIQUE: bool = true;
    type Value = String;

    fn values(row: &proto::AcmeAccount) -> Vec<String> {
        match row.directory.is_empty() {
            true => Vec::new(),
            false => vec![row.directory.clone()],
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
struct DirectoryIndexes {
    entries: Entries<ByDirectoryKind, ByDirectory>,
    counted: Counted<ByDirectoryKind, ByDirectory>,
}

impl Indexes<ByDirectoryKind> for DirectoryIndexes {
    fn put(&mut self, key: &String, row: &proto::AcmeAccount) {
        self.entries.put(key, row);
        self.counted.put(key, row);
    }

    fn delete(&mut self, key: &String, row: &proto::AcmeAccount) {
        self.entries.delete(key, row);
        self.counted.delete(key, row);
    }
}

impl Has<ByDirectoryKind, ByDirectory> for DirectoryIndexes {
    fn entries(&self) -> &Entries<ByDirectoryKind, ByDirectory> {
        &self.entries
    }
}

impl Counts<ByDirectoryKind, ByDirectory> for DirectoryIndexes {
    fn counted(&self) -> &Counted<ByDirectoryKind, ByDirectory> {
        &self.counted
    }
}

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

#[test]
fn a_put_keeps_a_row_s_place_a_delete_takes_it_out_and_a_new_row_goes_last() {
    let mut table = Table::<Accounts>::of(vec![
        account("a", "x", 1),
        account("b", "x", 1),
        account("c", "x", 1),
    ])
    .expect("three keys");
    assert_eq!(issuers(&table), ["a", "b", "c"], "taken in in list order");
    table.put(account("b", "y", 2));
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
    table.put(account("a", "x", 3));
    assert_eq!(issuers(&table), ["b", "c", "a"], "a new row goes last");
    table.delete(&"b".into());
    table.put(account("b", "x", 4));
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
                table.put(account(&issuer, &directory, step as u8));
            }
        }
        let mut scanned: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in table.scan(..) {
            for value in ByDirectory::values(row) {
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
    let mut table = Table::<ByDirectoryKind>::default();
    table.put(account("a", "x", 1));
    assert_eq!(
        table
            .clashes::<ByDirectory>(&"b".into(), &account("b", "x", 2))
            .map(|row| row.issuer.clone()),
        Some(String::from("a"))
    );
    assert!(
        table
            .clashes::<ByDirectory>(&"a".into(), &account("a", "x", 2))
            .is_none(),
        "a row does not clash with itself"
    );
    assert!(
        table
            .clashes::<ByDirectory>(&"b".into(), &account("b", "y", 2))
            .is_none()
    );
}

#[test]
fn a_version_held_is_never_changed_by_later_writes() {
    let mut table = Table::<ByDirectoryKind>::default();
    for n in 0..100u8 {
        table.put(account(&format!("i{n}"), &format!("d{}", n % 5), n));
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
                table.put(account(&issuer, &format!("d{}", n % 9), n as u8));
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
    state.put::<Accounts>(account("a", "x", 2));
    state.put::<Accounts>(account("a", "x", 3));
    state.put::<Accounts>(account("b", "x", 4));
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
    table.put(account("c", "x", 1));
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
