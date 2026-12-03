//! How fast a move's memory travels to the worker it moves to, through the
//! real senders and the real receiving worker, over its peer socket: pages
//! scattered one by one against the same bytes in one piece.

use super::*;
use crate::work::straight::{self, Run};

const PAGE: u64 = 4096;
const SENT: u64 = 20 * MIB;

/// A machine's memory to send from: every page holds bytes of its own, none
/// of them all zeros.
struct Patterned(Vec<u8>);

impl Patterned {
    fn new(size: u64) -> Arc<Self> {
        Arc::new(Self(
            (0..size)
                .map(|at| u8::try_from(at % 251).unwrap_or(0) | 1)
                .collect(),
        ))
    }
}

impl crate::memory::PagesOut for Patterned {
    fn read(&self, at: u64, into: &mut [u8]) -> anyhow::Result<()> {
        let at = usize::try_from(at)?;
        into.copy_from_slice(&self.0[at..at + into.len()]);
        Ok(())
    }
}

/// `SENT` bytes as every other page, so that no two runs touch.
fn scattered() -> Vec<Run> {
    (0..SENT / PAGE)
        .map(|page| Run {
            at: page * 2 * PAGE,
            len: PAGE,
        })
        .collect()
}

fn contiguous() -> Vec<Run> {
    vec![Run { at: 0, len: SENT }]
}

fn peer_of(coming: &Coming) -> crate::peers::Client {
    let traced = virtax_program::telemetry::grpc::traced_channel(
        virtax_program::unix_channel(coming._directory.path().join("workers.sock")),
        crate::proto::METHODS,
        virtax_program::telemetry::grpc::always_traced,
    );
    crate::proto::workers_client::WorkersClient::with_interceptor(
        traced,
        virtax_cluster::proof::NodeProof::default().carry(),
    )
}

fn mb_per_s(bytes: u64, took: Duration) -> f64 {
    bytes as f64 / took.as_secs_f64() / 1e6
}

/// Sends a last and a later round, each as `SENT` bytes scattered page by
/// page and in one piece, and prints how fast each went.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement: prints how fast a move's memory travels"]
async fn how_fast_a_moves_last_and_rounds_travel_scattered_against_in_one_piece() {
    let mut coming = coming().await;
    coming.sent().await;
    let shared = vec![peer_of(&coming)];
    let each: Vec<crate::peers::Client> =
        (0..straight::STREAMS).map(|_| peer_of(&coming)).collect();
    let memory = Patterned::new(64 * MIB);
    let mut figures = Vec::new();
    let one = straight::Takes::default();
    let packed = straight::Takes {
        runs: true,
        parts: false,
    };
    let parted = straight::Takes {
        runs: true,
        parts: true,
    };
    for (shape, runs, takes, peers) in [
        ("scattered, one run a chunk", scattered(), one, &shared),
        ("contiguous, one run a chunk", contiguous(), one, &shared),
        ("scattered, runs packed", scattered(), packed, &shared),
        ("contiguous, runs packed", contiguous(), packed, &shared),
        ("scattered, last in parts", scattered(), parted, &shared),
        ("contiguous, last in parts", contiguous(), parted, &shared),
        (
            "scattered, last in parts, a connection each",
            scattered(),
            parted,
            &each,
        ),
        (
            "contiguous, last in parts, a connection each",
            contiguous(),
            parted,
            &each,
        ),
    ] {
        let units = straight::units(&runs);
        let messages_hint = units.len();
        let started = Instant::now();
        let (sent, ready_us) = straight::send_last(
            peers,
            Arc::clone(&memory) as Arc<dyn crate::memory::PagesOut>,
            units.clone(),
            "m",
            vec![9, 9],
            takes,
            "",
            0,
        )
        .await
        .expect("the last is taken");
        let last_took = started.elapsed();
        assert_eq!(sent.data, SENT);
        let round = straight::send_round(
            peers,
            Arc::clone(&memory) as Arc<dyn crate::memory::PagesOut>,
            units,
            "m",
            1,
            "",
            takes.runs,
            "",
            0,
        )
        .await
        .expect("the round is held");
        assert_eq!(round.data, SENT);
        let laid = coming.memory.0.lock().unwrap().pages.clone();
        for unit in straight::units(&runs) {
            let at = usize::try_from(unit.at).unwrap();
            let len = usize::try_from(unit.len).unwrap();
            let found = laid
                .iter()
                .find(|((_, laid_at), _)| *laid_at == unit.at)
                .map(|(_, bytes)| bytes.as_slice());
            assert_eq!(
                found,
                Some(&memory.0[at..at + len]),
                "{shape}: the pages at {at} are laid as sent"
            );
        }
        coming.memory.0.lock().unwrap().pages.clear();
        figures.push(format!(
            "{shape}: units={messages_hint} last={last_took:?} ({:.0} MB/s, ready_us={ready_us}) round={:?} ({:.0} MB/s over {} calls)",
            mb_per_s(SENT, last_took),
            round.took,
            mb_per_s(SENT, round.took),
            straight::STREAMS,
        ));
    }
    for figure in &figures {
        eprintln!("FIGURES {figure}");
    }
    coming.end().await;
}

fn part_chunks(
    part: u32,
    parts: u32,
    state: Vec<u8>,
    pages: &[u64],
) -> Vec<crate::proto::LastChunk> {
    let mut chunks = vec![crate::proto::LastChunk {
        machine: "m".into(),
        state,
        part,
        parts,
        ..Default::default()
    }];
    chunks.extend(pages.iter().map(|page| crate::proto::LastChunk {
        at: page * PAGE,
        data: vec![u8::try_from(page % 200).unwrap_or(0) + 1; PAGE as usize].into(),
        ..Default::default()
    }));
    chunks
}

/// A last sent over several calls, its state on the first, is ready only
/// once every part is laid: the first part's call answers after the others,
/// and every page of every part is in the machine's memory then.
#[tokio::test]
async fn a_last_in_parts_is_ready_only_once_every_part_is_laid() {
    let mut coming = coming().await;
    coming.sent().await;
    let mut first = coming.client.clone();
    let parts = 3;
    let answered = tokio::spawn(async move {
        first
            .last(tokio_stream::iter(part_chunks(
                0,
                parts,
                vec![9, 9],
                &[10, 11],
            )))
            .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !answered.is_finished(),
        "the first part does not answer while the others are not laid"
    );
    for (part, pages) in [(1, [20, 21]), (2, [30, 31])] {
        coming
            .client
            .last(tokio_stream::iter(part_chunks(
                part,
                parts,
                Vec::new(),
                &pages,
            )))
            .await
            .expect("a part is laid");
    }
    tokio::time::timeout(Duration::from_secs(5), answered)
        .await
        .expect("the first part answers once the others are laid")
        .expect("the call ends")
        .expect("the last is ready");
    let laid = coming.memory.0.lock().unwrap().pages.clone();
    for page in [10u64, 11, 20, 21, 30, 31] {
        assert!(
            laid.iter().any(|((_, at), bytes)| *at == page * PAGE
                && bytes[0] == u8::try_from(page % 200).unwrap_or(0) + 1),
            "page {page} is laid"
        );
    }
    coming.end().await;
}

fn page_chunk(attempt: &str, first: bool, page: u64, byte: u8) -> crate::proto::PageChunk {
    crate::proto::PageChunk {
        machine: if first { "m".into() } else { String::new() },
        attempt: if first { attempt.into() } else { String::new() },
        round: 1,
        at: page * PAGE,
        data: vec![byte; PAGE as usize].into(),
        ..Default::default()
    }
}

async fn expect_attempt(coming: &mut Coming, attempt: &str) {
    coming
        .client
        .expect(crate::proto::ExpectRequest {
            attempt: attempt.into(),
            machine: "m".into(),
            from: "worker-0".into(),
            built: None,
        })
        .await
        .expect("the machine is expected under the new attempt");
}

fn laid_at(coming: &Coming, page: u64, byte: u8) -> bool {
    coming
        .memory
        .0
        .lock()
        .unwrap()
        .pages
        .iter()
        .any(|((_, at), bytes)| *at == page * PAGE && bytes.first() == Some(&byte))
}

/// A call of the move's pages naming an attempt other than the one the
/// machine is expected under is refused and lays nothing; one naming it is
/// laid.
#[tokio::test]
async fn pages_of_an_attempt_not_expected_are_not_laid() {
    let mut coming = coming().await;
    coming.sent().await;
    expect_attempt(&mut coming, "second").await;
    coming.sent().await;
    let refused = coming
        .client
        .pages(tokio_stream::iter(vec![page_chunk(
            "first", true, 40, 0x41,
        )]))
        .await;
    assert!(refused.is_err(), "the earlier attempt's call is refused");
    assert!(!laid_at(&coming, 40, 0x41), "and lays nothing");
    coming
        .client
        .pages(tokio_stream::iter(vec![page_chunk(
            "second", true, 41, 0x42,
        )]))
        .await
        .expect("the attempt expected is laid");
    assert!(laid_at(&coming, 41, 0x42));
    coming.end().await;
}

/// A call under way when the machine comes to be expected under another
/// attempt lays none of its chunks after that.
#[tokio::test]
async fn a_call_of_an_earlier_attempt_lays_nothing_once_another_is_expected() {
    let mut coming = coming().await;
    coming.sent().await;
    expect_attempt(&mut coming, "first").await;
    coming.sent().await;
    let (chunks, stream) = tokio::sync::mpsc::channel(4);
    let mut call = coming.client.clone();
    let held = tokio::spawn(async move {
        call.pages(tokio_stream::wrappers::ReceiverStream::new(stream))
            .await
    });
    chunks
        .send(page_chunk("first", true, 50, 0x51))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !laid_at(&coming, 50, 0x51) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the first chunk is laid while its attempt is expected");
    expect_attempt(&mut coming, "second").await;
    let _ = chunks.send(page_chunk("first", false, 51, 0x52)).await;
    drop(chunks);
    let ended = tokio::time::timeout(Duration::from_secs(5), held)
        .await
        .expect("the call ends")
        .expect("the call's task ends");
    assert!(ended.is_err(), "the earlier attempt's call fails");
    assert!(
        !laid_at(&coming, 51, 0x52),
        "and lays nothing once another attempt is expected"
    );
    coming.end().await;
}

/// A round-1 call of a move's attempt that is called off while the call is
/// still open lays nothing into the memory of the attempt expected next,
/// even once that attempt made its regions under the same memory name and
/// laid its round 0 there (03b1f89e laid it, over the newer page).
#[tokio::test]
async fn a_call_of_a_called_off_attempt_lays_nothing_into_the_next_attempts_memory() {
    let mut coming = coming().await;
    expect_attempt(&mut coming, "first").await;
    let (chunks, stream) = tokio::sync::mpsc::channel(4);
    let mut call = coming.client.clone();
    let held = tokio::spawn(async move {
        call.pages(tokio_stream::wrappers::ReceiverStream::new(stream))
            .await
    });
    chunks
        .send(page_chunk("first", true, 50, 0x51))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !laid_at(&coming, 50, 0x51) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the first chunk is laid while its attempt is expected");
    coming
        .client
        .forget(crate::proto::ForgetRequest {
            attempt: "first".into(),
            machine: "m".into(),
            from: "worker-0".into(),
        })
        .await
        .expect("the call-off is answered");
    expect_attempt(&mut coming, "second").await;
    let mut round_0 = page_chunk("second", true, 51, 0x60);
    round_0.round = 0;
    coming
        .client
        .pages(tokio_stream::iter(vec![round_0]))
        .await
        .expect("the next attempt's round 0 is held");
    assert!(
        laid_at(&coming, 51, 0x60),
        "the next attempt's page is laid"
    );
    let _ = chunks.send(page_chunk("first", false, 51, 0x52)).await;
    drop(chunks);
    let ended = tokio::time::timeout(Duration::from_secs(5), held)
        .await
        .expect("the call ends")
        .expect("the call's task ends");
    assert!(ended.is_err(), "the called-off attempt's call fails");
    assert!(
        !laid_at(&coming, 51, 0x52),
        "the called-off attempt's late chunk is not laid over the next attempt's page"
    );
    assert!(
        laid_at(&coming, 51, 0x60),
        "the next attempt's page stays as it sent it"
    );
    coming.end().await;
}

/// A call-off that comes while a chunk's write is stuck, as one stuck in the
/// kernel would be, holds no runtime thread behind it and revokes the attempt
/// at once: the stuck call lays none of the chunks queued behind that write;
/// the region it writes into is left over, and the next attempt makes none
/// over it while it is in use, and lays its own once it is free.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_stuck_write_holds_nothing_behind_it_and_nothing_is_laid_after_its_attempt_is_called_off()
{
    let mut coming = coming().await;
    expect_attempt(&mut coming, "first").await;
    let gate: crate::work::tests::Gate =
        Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    {
        let mut module = coming.memory.0.lock().unwrap();
        module.gated_write = Some((60 * PAGE, Arc::clone(&gate)));
        let closed = Arc::clone(&gate);
        module.in_use = Some(Arc::new(move || !*closed.0.lock().unwrap()));
    }
    let (chunks, stream) = tokio::sync::mpsc::channel(4);
    let mut call = coming.client.clone();
    let held = tokio::spawn(async move {
        call.pages(tokio_stream::wrappers::ReceiverStream::new(stream))
            .await
    });
    chunks
        .send(page_chunk("first", true, 60, 0x61))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    chunks
        .send(page_chunk("first", false, 61, 0x62))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let bound = crate::work::laying::LAY_BOUND + Duration::from_secs(3);
    tokio::time::timeout(
        bound,
        coming.client.forget(crate::proto::ForgetRequest {
            attempt: "first".into(),
            machine: "m".into(),
            from: "worker-0".into(),
        }),
    )
    .await
    .expect("the call-off is answered within the bound, not when the write ends")
    .expect("the call-off is answered");
    tokio::time::timeout(bound, expect_attempt(&mut coming, "second"))
        .await
        .expect("the next attempt is expected within the bound");
    let round_0 = || {
        let mut chunk = page_chunk("second", true, 62, 0x63);
        chunk.round = 0;
        chunk
    };
    let refused = coming
        .client
        .pages(tokio_stream::iter(vec![round_0()]))
        .await
        .expect_err("no region is made over the one the stuck write still uses");
    assert!(
        refused.message().contains("still in use"),
        "it says why: {}",
        refused.message()
    );
    {
        let (open, opened) = &*gate;
        *open.lock().unwrap() = true;
        opened.notify_all();
    }
    drop(chunks);
    let ended = tokio::time::timeout(Duration::from_secs(5), held)
        .await
        .expect("the stuck call ends")
        .expect("the call's task ends");
    assert!(ended.is_err(), "the stuck call is not held");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !laid_at(&coming, 61, 0x62),
        "the chunk queued behind the stuck write is not laid once its attempt is called off"
    );
    coming
        .client
        .pages(tokio_stream::iter(vec![round_0()]))
        .await
        .expect("once the left-over region is free the next attempt's round 0 is held");
    assert!(laid_at(&coming, 62, 0x63), "and laid");
    coming.end().await;
}

/// Once a call of a round sent again on fresh connections has begun, a call
/// of the stalled round lays no more of its chunks, and a call of the stalled
/// round that comes only now, even after the next round began, is refused.
#[tokio::test]
async fn a_stalled_calls_chunks_are_not_laid_once_the_round_sent_again_has_begun() {
    let mut coming = coming().await;
    expect_attempt(&mut coming, "first").await;
    let (chunks, stream) = tokio::sync::mpsc::channel(4);
    let mut call = coming.client.clone();
    let stalled = tokio::spawn(async move {
        call.pages(tokio_stream::wrappers::ReceiverStream::new(stream))
            .await
    });
    chunks
        .send(page_chunk("first", true, 70, 0x71))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !laid_at(&coming, 70, 0x71) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the stalled call's first chunk is laid before the round is sent again");
    let mut again = page_chunk("first", true, 71, 0x72);
    again.again = 1;
    coming
        .client
        .pages(tokio_stream::iter(vec![again]))
        .await
        .expect("the round sent again is held");
    assert!(laid_at(&coming, 71, 0x72), "the round sent again is laid");
    let _ = chunks.send(page_chunk("first", false, 71, 0x73)).await;
    drop(chunks);
    let ended = tokio::time::timeout(Duration::from_secs(5), stalled)
        .await
        .expect("the stalled call ends")
        .expect("the call's task ends");
    assert!(ended.is_err(), "the stalled call fails");
    assert!(
        !laid_at(&coming, 71, 0x73) && laid_at(&coming, 71, 0x72),
        "its late chunk is not laid over the round sent again"
    );
    let mut next = page_chunk("first", true, 72, 0x74);
    next.again = 1;
    next.round = 2;
    coming
        .client
        .pages(tokio_stream::iter(vec![next]))
        .await
        .expect("the next round is held");
    let late = coming
        .client
        .pages(tokio_stream::iter(vec![page_chunk(
            "first", true, 72, 0x75,
        )]))
        .await;
    let status = late.expect_err("a call of the stalled round that comes only now is refused");
    assert_eq!(
        status.code(),
        tonic::Code::FailedPrecondition,
        "{}",
        status.message()
    );
    assert!(
        !laid_at(&coming, 72, 0x75) && laid_at(&coming, 72, 0x74),
        "and lays nothing over the next round"
    );
    coming.end().await;
}

/// A part of an earlier attempt's last does not count as a part of the
/// last of the attempt expected now.
#[tokio::test]
async fn a_part_of_an_earlier_attempts_last_does_not_count_for_the_next() {
    let mut coming = coming().await;
    coming.sent().await;
    expect_attempt(&mut coming, "second").await;
    coming.sent().await;
    let mut stale = part_chunks(1, 2, Vec::new(), &[60]);
    stale[0].attempt = "first".into();
    assert!(
        coming.client.last(tokio_stream::iter(stale)).await.is_err(),
        "the earlier attempt's part is refused"
    );
    let mut first = part_chunks(0, 2, vec![9, 9], &[61]);
    first[0].attempt = "second".into();
    let mut call = coming.client.clone();
    let answered = tokio::spawn(async move { call.last(tokio_stream::iter(first)).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !answered.is_finished(),
        "part 0 of the attempt expected waits for its own other part"
    );
    let mut own = part_chunks(1, 2, Vec::new(), &[62]);
    own[0].attempt = "second".into();
    coming
        .client
        .last(tokio_stream::iter(own))
        .await
        .expect("its own part is laid");
    tokio::time::timeout(Duration::from_secs(5), answered)
        .await
        .expect("part 0 answers once its own part is laid")
        .expect("the call ends")
        .expect("the last is ready");
    coming.end().await;
}
