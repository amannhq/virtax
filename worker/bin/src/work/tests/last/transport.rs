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
    let peer = peer_of(&coming);
    let memory = Patterned::new(64 * MIB);
    let mut figures = Vec::new();
    for (shape, runs, packed) in [
        ("scattered, one run a chunk", scattered(), false),
        ("contiguous, one run a chunk", contiguous(), false),
        ("scattered, runs packed", scattered(), true),
        ("contiguous, runs packed", contiguous(), true),
    ] {
        let units = straight::units(&runs);
        let messages_hint = units.len();
        let started = Instant::now();
        let (sent, ready_us) = straight::send_last(
            &peer,
            Arc::clone(&memory) as Arc<dyn crate::memory::PagesOut>,
            units.clone(),
            "m",
            vec![9, 9],
            packed,
        )
        .await
        .expect("the last is taken");
        let last_took = started.elapsed();
        assert_eq!(sent.data, SENT);
        let round = straight::send_round(
            &peer,
            Arc::clone(&memory) as Arc<dyn crate::memory::PagesOut>,
            units,
            "m",
            1,
            "",
            packed,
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
