//! Laying a coming machine's pages into its memory here: each call's chunks
//! on a thread of its own, so that the call reads its next chunk while the
//! one before is laid, and a chunk of many runs is laid in one go.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};

use super::{Cluster, Processes, Shared, lock};
use crate::names::MachineId;

impl<C: Cluster, P: Processes> Shared<C, P> {
    /// The attempt machine `id`'s move is expected under here.
    pub(super) fn attempt_of(&self, id: &MachineId) -> Attempt {
        Arc::clone(lock(&self.attempts).entry(id.clone()).or_default())
    }

    /// Has machine `id`'s move expected under `attempt` from now on, or
    /// under none once it is forgotten: a call of another attempt lays no
    /// chunk after this returns, nor one of any once it is forgotten.
    pub(super) fn expect_attempt(&self, id: &MachineId, attempt: Option<String>) {
        let expected = self.attempt_of(id);
        let forgotten = attempt.is_none();
        *expected
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = attempt;
        if forgotten {
            lock(&self.attempts).remove(id);
        }
    }
}

/// One chunk as a call reads it: its data at `at`, or `zeros` bytes of zeros
/// there, or, when `runs` is not empty, each of its runs in turn.
pub struct Chunk {
    pub at: u64,
    pub data: bytes::Bytes,
    pub zeros: u64,
    pub runs: Vec<crate::proto::Run>,
}

/// What a call's chunks laid, and how long laying them took.
#[derive(Debug, Default, Clone, Copy)]
pub struct Laid {
    pub bytes: u64,
    pub took: Duration,
}

/// The attempt of a coming machine's move whose pages may be laid here now:
/// none once the move is forgotten. A new attempt takes it for writing, so a
/// call of an earlier attempt lays no chunk once the new one has begun.
pub type Attempt = Arc<std::sync::RwLock<Option<String>>>;

/// The laying of one call's chunks, on a thread of its own.
pub struct Laying {
    sending: tokio::sync::mpsc::Sender<Chunk>,
    thread: tokio::task::JoinHandle<anyhow::Result<Laid>>,
}

/// Chunks read ahead of the one being laid.
const AHEAD: usize = 2;

impl Laying {
    /// Lays a call's chunks into memory `name` while `attempt` is the
    /// attempt the move is expected under, which the call named as `ours`.
    /// A call that names no attempt, from a worker older than attempts on
    /// pages, is laid as before.
    pub fn start(
        memory: Arc<dyn crate::memory::Memory>,
        name: String,
        attempt: Attempt,
        ours: String,
    ) -> Self {
        let (sending, mut chunks) = tokio::sync::mpsc::channel::<Chunk>(AHEAD);
        let thread = tokio::task::spawn_blocking(move || {
            let mut laid = Laid::default();
            while let Some(chunk) = chunks.blocking_recv() {
                let expected = attempt
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !ours.is_empty() && expected.as_deref() != Some(ours.as_str()) {
                    bail!(
                        "attempt {ours:?} of the move is not the one expected here ({:?}): its pages are not laid",
                        *expected
                    );
                }
                let started = Instant::now();
                let into = Named {
                    memory: memory.as_ref(),
                    name: &name,
                };
                laid.bytes += lay(&into, chunk)?;
                laid.took += started.elapsed();
                drop(expected);
            }
            Ok(laid)
        });
        Self { sending, thread }
    }

    /// Hands a chunk to the laying thread, waiting while it is `AHEAD`
    /// chunks behind; when that thread has stopped, its failure.
    pub async fn lay(&mut self, chunk: Chunk) -> anyhow::Result<()> {
        if self.sending.send(chunk).await.is_ok() {
            return Ok(());
        }
        let (sending, _) = tokio::sync::mpsc::channel(1);
        let stopped = std::mem::replace(&mut self.sending, sending);
        drop(stopped);
        match (&mut self.thread).await {
            Ok(Err(error)) => Err(error),
            Ok(Ok(_)) => Err(anyhow!("laying the coming machine's pages stopped early")),
            Err(error) => {
                Err(anyhow::Error::from(error)
                    .context("laying the coming machine's pages ended early"))
            }
        }
    }

    /// Waits until every chunk handed over is laid.
    pub async fn done(self) -> anyhow::Result<Laid> {
        drop(self.sending);
        self.thread
            .await
            .context("laying the coming machine's pages ended early")?
    }
}

/// Where a chunk is laid.
trait Target {
    fn write(&self, at: u64, data: &[u8]) -> anyhow::Result<()>;
    fn zero(&self, at: u64, len: u64) -> anyhow::Result<()>;
}

/// A coming machine's memory here, by its name.
struct Named<'a> {
    memory: &'a dyn crate::memory::Memory,
    name: &'a str,
}

impl Target for Named<'_> {
    fn write(&self, at: u64, data: &[u8]) -> anyhow::Result<()> {
        self.memory.write(self.name, at, data)
    }

    fn zero(&self, at: u64, len: u64) -> anyhow::Result<()> {
        self.memory.zero(self.name, at, len)
    }
}

/// Lays one chunk; answers the bytes laid, zeros included.
fn lay(memory: &dyn Target, chunk: Chunk) -> anyhow::Result<u64> {
    if chunk.runs.is_empty() {
        if chunk.data.is_empty() {
            if chunk.zeros > 0 {
                memory.zero(chunk.at, chunk.zeros)?;
            }
            return Ok(chunk.zeros);
        }
        memory.write(chunk.at, &chunk.data)?;
        return Ok(chunk.data.len() as u64);
    }
    let mut offset = 0usize;
    let mut bytes = 0;
    for run in &chunk.runs {
        if run.zeros {
            memory.zero(run.at, run.len)?;
        } else {
            let len = usize::try_from(run.len)?;
            let part = chunk
                .data
                .get(offset..offset + len)
                .ok_or_else(|| anyhow!("a chunk whose runs name more bytes than it carries"))?;
            memory.write(run.at, part)?;
            offset += len;
        }
        bytes += run.len;
    }
    if offset != chunk.data.len() {
        bail!(
            "a chunk carries {} bytes and its runs name {offset}",
            chunk.data.len()
        );
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Taken(std::sync::Mutex<Vec<(u64, Vec<u8>)>>);

    impl Taken {
        fn taken(&self) -> Vec<(u64, Vec<u8>)> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Target for Taken {
        fn write(&self, at: u64, data: &[u8]) -> anyhow::Result<()> {
            self.0.lock().unwrap().push((at, data.to_vec()));
            Ok(())
        }

        fn zero(&self, at: u64, len: u64) -> anyhow::Result<()> {
            self.0
                .lock()
                .unwrap()
                .push((at, vec![0; usize::try_from(len)?]));
            Ok(())
        }
    }

    #[test]
    fn a_chunk_of_runs_is_laid_run_by_run_from_its_data_in_turn() {
        let memory = Taken::default();
        let laid = lay(
            &memory,
            Chunk {
                at: 0,
                data: [vec![1u8; 4096], vec![2u8; 8192]].concat().into(),
                zeros: 0,
                runs: vec![
                    crate::proto::Run {
                        at: 0,
                        len: 4096,
                        zeros: false,
                    },
                    crate::proto::Run {
                        at: 16384,
                        len: 4096,
                        zeros: true,
                    },
                    crate::proto::Run {
                        at: 40960,
                        len: 8192,
                        zeros: false,
                    },
                ],
            },
        )
        .expect("laid");
        assert_eq!(laid, 16384);
        assert_eq!(
            memory.taken(),
            vec![
                (0, vec![1u8; 4096]),
                (16384, vec![0u8; 4096]),
                (40960, vec![2u8; 8192]),
            ]
        );
    }

    #[test]
    fn a_chunk_whose_runs_and_data_differ_is_refused() {
        let memory = Taken::default();
        let run = |len| crate::proto::Run {
            at: 0,
            len,
            zeros: false,
        };
        for (data, runs) in [(4096, vec![run(8192)]), (8192, vec![run(4096)])] {
            let laid = lay(
                &memory,
                Chunk {
                    at: 0,
                    data: vec![1; data].into(),
                    zeros: 0,
                    runs,
                },
            );
            assert!(laid.is_err(), "{data} bytes against their runs");
        }
    }
}
