//! This build takes in the keep a released build's node wrote, the way a
//! node does at start, through the takes_in tool: the keep in
//! cluster/tests/takes-in/keep.tar.gz is written by the build named in written-by
//! (cluster/tests/takes-in/make), from the run of a same_state seed, with
//! part of the run applied and kept and the rest only in its log. What the
//! start comes to has the rows of every kind the seed's run leaves here, the
//! copy it was given is not changed, and the same keep with two rows of one
//! member planted in its kept state is refused in the node's words, with the
//! key's length and not the key.

#![allow(deprecated, reason = "the harness's modules build agreed states whole")]
#![allow(dead_code, reason = "the harness's modules, of which this uses a part")]

#[path = "same_state/adapter.rs"]
mod adapter;
#[path = "same_state/canonical.rs"]
mod canonical;
#[path = "same_state/generator.rs"]
mod generator;
#[path = "../examples/takes_in.rs"]
mod takes_in;

use virtax_cluster::proto;
use virtax_machine::proto as model;

fn fixture() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/takes-in")
}

/// SEED, RULES and APPLIED as the fixture was written.
fn written() -> (u64, u32, usize) {
    let line = std::fs::read_to_string(fixture().join("written-by")).expect("written-by");
    let words: Vec<&str> = line.split_whitespace().collect();
    (
        words[2].parse().expect("seed"),
        words[4].parse().expect("rules"),
        words[6].parse().expect("applied"),
    )
}

fn copy_of_keep(into: &std::path::Path) -> std::path::PathBuf {
    let status = std::process::Command::new("tar")
        .arg("-C")
        .arg(into)
        .arg("-xzf")
        .arg(fixture().join("keep.tar.gz"))
        .status()
        .expect("tar");
    assert!(status.success(), "the keep unpacks");
    into.join("keep")
}

#[tokio::test(flavor = "current_thread")]
async fn the_keep_of_the_released_build_is_taken_in_with_every_row_of_the_seeds_run() {
    let (seed, rules, applied) = written();
    let directory = tempfile::tempdir().expect("a directory");
    let keep = copy_of_keep(directory.path());
    let report = takes_in::take_in(&keep, &directory.path().join("scratch"))
        .await
        .expect("taken in");
    assert!(!report.failed, "{:#?}", report.lines);
    let changes = generator::generated(seed, 1_500);
    let mut state = adapter::hold_whole(&generator::start(rules, seed));
    for change in changes.clone() {
        adapter::apply(&mut state, change);
    }
    let expected = takes_in::rows(&prost::Message::encode_to_vec(&adapter::whole(&state)));
    assert_eq!(
        report.started.as_ref(),
        Some(&expected),
        "{:#?}",
        report.lines
    );
    assert!(
        report.replayed > 0
            && report.replayed as usize <= changes.len() - applied.min(changes.len()) + 500,
        "the start replays what was not kept: {}",
        report.replayed
    );
    assert!(report.unchanged, "{:#?}", report.lines);
}

#[tokio::test(flavor = "current_thread")]
async fn two_rows_of_one_member_planted_in_the_kept_state_are_refused_in_words_with_the_keys_length()
 {
    let directory = tempfile::tempdir().expect("a directory");
    let keep = copy_of_keep(directory.path());
    let connection = rusqlite::Connection::open(keep.join("state.sqlite")).expect("opens");
    let kept: Vec<u8> = connection
        .query_row("SELECT state FROM kept", [], |row| row.get(0))
        .expect("a kept state");
    let members = proto::STATE_FIELDS
        .iter()
        .find(|(name, _)| *name == "members")
        .map(|(_, number)| *number)
        .expect("members");
    let mut left = kept.as_slice();
    let mut planted = None;
    while !left.is_empty() {
        let start = kept.len() - left.len();
        let (number, wire) = prost::encoding::decode_key(&mut left).expect("a key");
        prost::encoding::skip_field(wire, number, &mut left, Default::default()).expect("a field");
        if number == members {
            planted = Some(kept[start..kept.len() - left.len()].to_vec());
            break;
        }
    }
    let planted = planted.expect("the kept state has a member");
    let mut twice = kept.clone();
    twice.extend_from_slice(&planted);
    connection
        .execute("UPDATE kept SET state = ?1", [&twice])
        .expect("planted");
    drop(connection);
    let report = takes_in::take_in(&keep, &directory.path().join("scratch"))
        .await
        .expect("read");
    assert!(report.failed);
    assert!(report.unchanged, "{:#?}", report.lines);
    let said = report.refused.first().expect("refused");
    assert_eq!(
        said,
        "the kept state cannot be read: the state lists rows no table holds: members: two rows of key <a key of 4 bytes>: the kind's key is not what tells its things apart; it is not opened, and a person must look at it"
    );
    let _ = (std::any::type_name::<model::Size>(), canonical::descriptors);
}
