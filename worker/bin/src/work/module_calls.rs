//! The host module's calls a move makes while its machine runs or is held
//! still, each on a blocking thread. Such a call takes as long as what it
//! goes through: the pages written since it was last asked take about 5 µs
//! a run, 73 ms for 11,220 runs, and letting go of this worker's mapping of
//! a machine's memory took 243 ms for one of 14 GiB. On a thread of the runtime
//! it would hold back every task queued on that thread meanwhile, and a task
//! the move itself just woke, such as the storage link sending its Release,
//! waits there with no other thread to take it.

use std::sync::Arc;

use anyhow::Context;

use super::{blocking, straight};
use crate::memory::{Memory, PagesOut};
use crate::names::{MemoryLayerName, RegionName};

/// A region of a moving machine's memory: its name, where it starts in the
/// machine's memory, and its size.
pub(super) type Placed = (RegionName, u64, u64);

/// The runs of the machine's memory written in `regions` since the host
/// module was last asked, each placed in the machine's memory.
pub(super) async fn written(
    memory: &Arc<dyn Memory>,
    regions: Vec<Placed>,
) -> anyhow::Result<Vec<straight::Run>> {
    let memory = Arc::clone(memory);
    blocking(move || {
        let mut runs = Vec::new();
        for (region, at, size) in &regions {
            for (from, len) in memory.written(region, *size)? {
                runs.push(straight::Run { at: at + from, len });
            }
        }
        anyhow::Ok(runs)
    })
    .await
}

/// The runs each of `layers` holds of its own, each layer given with where
/// its region starts in the machine's memory.
pub(super) async fn holding(
    memory: &Arc<dyn Memory>,
    layers: Vec<(MemoryLayerName, u64)>,
) -> anyhow::Result<Vec<straight::Run>> {
    let memory = Arc::clone(memory);
    blocking(move || {
        let mut runs = Vec::new();
        for (layer, at) in &layers {
            let held = memory.holds(layer).with_context(|| {
                format!("the host module does not say what the layer {layer} of the machine's memory holds")
            })?;
            for (from, len) in held {
                runs.push(straight::Run {
                    at: at + from,
                    len,
                });
            }
        }
        anyhow::Ok(runs)
    })
    .await
}

/// Which reader of a moving machine's memory a move takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum For {
    /// The rounds, read while the machine runs.
    Rounds,
    /// The last, read while it is held still.
    Last,
}

/// A reader of the memory `name`, whose regions are `regions`, for `what`.
pub(super) async fn reading(
    memory: &Arc<dyn Memory>,
    name: String,
    regions: Vec<Placed>,
    what: For,
) -> anyhow::Result<Reader> {
    let memory = Arc::clone(memory);
    let reader = blocking(move || match what {
        For::Rounds => memory.reading(&name, &regions),
        For::Last => memory.reading_last(&name, &regions),
    })
    .await?;
    Ok(Reader(Some(reader)))
}

/// A reader of a moving machine's memory that is never let go on a thread
/// of the runtime: [`let_go`] lets go of it on a blocking thread and waits
/// for that, and dropped otherwise, on an early return or as its task is
/// aborted, it is handed to a blocking thread to let go of there.
pub(super) struct Reader(Option<Arc<dyn PagesOut>>);

impl Reader {
    /// The reader, to read through: what is handed out of it is let go of
    /// wherever its holder drops it, so it is held only while this is.
    pub(super) fn share(&self) -> Arc<dyn PagesOut> {
        Arc::clone(
            self.0
                .as_ref()
                .expect("a reader is held until it is let go"),
        )
    }
}

impl std::ops::Deref for Reader {
    type Target = dyn PagesOut;

    fn deref(&self) -> &Self::Target {
        &**self
            .0
            .as_ref()
            .expect("a reader is held until it is let go")
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let Some(reader) = self.0.take() else {
            return;
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(move || drop(reader))),
            Err(_) => drop(reader),
        }
    }
}

/// Lets go of `reader`, its mapping undone on a blocking thread when this
/// was the last of it, and waited for: what follows does not overlap it.
pub(super) async fn let_go(mut reader: Reader) {
    if let Some(reader) = reader.0.take() {
        blocking(move || drop(reader)).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::memory::{Made, Outcome, Received};

    const CALL: Duration = Duration::from_millis(300);

    /// Host module calls that take [`CALL`] each, as one through many runs
    /// does, and a reader that takes as long to let go.
    #[derive(Default)]
    struct Slow {
        /// How many of its readers were let go.
        let_go: Arc<AtomicU64>,
    }

    struct SlowReader(Arc<AtomicU64>);

    impl PagesOut for SlowReader {
        fn read(&self, _: u64, into: &mut [u8]) -> anyhow::Result<()> {
            into.fill(0);
            Ok(())
        }
    }

    impl Drop for SlowReader {
        fn drop(&mut self) {
            std::thread::sleep(CALL);
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl Memory for Slow {
        fn create(
            &self,
            _: u64,
            _: &[MemoryLayerName],
            _: &MemoryLayerName,
        ) -> anyhow::Result<Made> {
            unreachable!("not a move's call")
        }
        fn map(&self, _: &RegionName, _: &str, _: u64) -> anyhow::Result<()> {
            unreachable!("not a move's call")
        }
        fn freeze(&self, _: &RegionName, _: &MemoryLayerName) -> anyhow::Result<Made> {
            unreachable!("not a move's call")
        }
        fn merge(
            &self,
            _: &RegionName,
            _: &[MemoryLayerName],
            _: &MemoryLayerName,
        ) -> anyhow::Result<Made> {
            unreachable!("not a move's call")
        }
        fn receive(&self, _: &MemoryLayerName, _: u64) -> anyhow::Result<Received> {
            unreachable!("not a move's call")
        }
        fn remove(&self, _: &RegionName) -> anyhow::Result<Outcome> {
            unreachable!("not a move's call")
        }
        fn forget(&self, _: &MemoryLayerName) -> anyhow::Result<Outcome> {
            unreachable!("not a move's call")
        }
        fn held(&self, _: &MemoryLayerName) -> anyhow::Result<u64> {
            unreachable!("not a move's call")
        }
        fn written(&self, _: &RegionName, _: u64) -> anyhow::Result<Vec<(u64, u64)>> {
            std::thread::sleep(CALL);
            Ok(vec![(0, 4096), (8192, 4096)])
        }
        fn holds(&self, _: &MemoryLayerName) -> anyhow::Result<Vec<(u64, u64)>> {
            std::thread::sleep(CALL);
            Ok(vec![(4096, 4096)])
        }
        fn reading(&self, _: &str, _: &[Placed]) -> anyhow::Result<Arc<dyn PagesOut>> {
            std::thread::sleep(CALL);
            Ok(Arc::new(SlowReader(Arc::clone(&self.let_go))))
        }
        fn reading_last(&self, _: &str, _: &[Placed]) -> anyhow::Result<Arc<dyn PagesOut>> {
            std::thread::sleep(CALL);
            Ok(Arc::new(SlowReader(Arc::clone(&self.let_go))))
        }
        fn write(&self, _: &str, _: u64, _: &[u8]) -> anyhow::Result<()> {
            unreachable!("not a move's call")
        }
        fn zero(&self, _: &str, _: u64, _: u64) -> anyhow::Result<()> {
            unreachable!("not a move's call")
        }
        fn unmap(&self, _: &str) {
            unreachable!("not a move's call")
        }
    }

    /// How many times a task ticked, every millisecond, while `call` ran as
    /// a task of its own: both are on the runtime's one thread, so a call made
    /// on that thread lets it tick not at all. (The test's own body runs on a
    /// thread of its own, not the runtime's.)
    async fn ticks_while<T: Send + 'static>(
        call: impl std::future::Future<Output = T> + Send + 'static,
    ) -> (T, u64) {
        let ticks = Arc::new(AtomicU64::new(0));
        let ticker = tokio::spawn({
            let ticks = Arc::clone(&ticks);
            async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    ticks.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
        tokio::task::yield_now().await;
        let before = ticks.load(Ordering::Relaxed);
        let done = tokio::spawn(call).await.expect("the call ends");
        let ticked = ticks.load(Ordering::Relaxed) - before;
        ticker.abort();
        (done, ticked)
    }

    /// Each host module call a move makes runs off the runtime's thread: a
    /// task on the runtime's one thread goes on while the call takes
    /// [`CALL`], as the storage link's task must while the module tells what
    /// a held machine wrote.
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn a_moves_host_module_calls_leave_the_runtimes_thread_free() {
        let memory: Arc<dyn Memory> = Arc::new(Slow::default());
        let regions = || vec![(RegionName::from("region-1"), 1 << 30, 1 << 30)];
        let least = 100;

        let (runs, ticked) = ticks_while({
            let memory = Arc::clone(&memory);
            async move { written(&memory, regions()).await }
        })
        .await;
        let runs = runs.expect("the pages written");
        assert_eq!(
            runs.iter().map(|run| (run.at, run.len)).collect::<Vec<_>>(),
            vec![(1 << 30, 4096), ((1 << 30) + 8192, 4096)],
            "placed in the machine's memory"
        );
        assert!(
            ticked >= least,
            "the runtime went on while the pages written were told: {ticked} ticks"
        );

        let layers = vec![(MemoryLayerName::from("lyr-1"), 1 << 30)];
        let (held, ticked) = ticks_while({
            let memory = Arc::clone(&memory);
            async move { holding(&memory, layers).await }
        })
        .await;
        assert_eq!(held.expect("what the layer holds").len(), 1);
        assert!(
            ticked >= least,
            "the runtime went on while a layer's pages were told: {ticked} ticks"
        );

        for what in [For::Rounds, For::Last] {
            let (reader, ticked) = ticks_while({
                let memory = Arc::clone(&memory);
                async move { reading(&memory, String::from("virtax-m"), regions(), what).await }
            })
            .await;
            let reader = reader.expect("a reader");
            assert!(
                ticked >= least,
                "the runtime went on while a reader for {what:?} was made: {ticked} ticks"
            );
            let ((), ticked) = ticks_while(let_go(reader)).await;
            assert!(
                ticked >= least,
                "the runtime went on while a reader for {what:?} was let go: {ticked} ticks"
            );
        }
    }

    /// A reader dropped rather than let go, as on an early return or with
    /// its task aborted, is let go of all the same, off the runtime's thread.
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn a_reader_dropped_is_let_go_off_the_runtimes_thread() {
        let slow = Slow::default();
        let let_go = Arc::clone(&slow.let_go);
        let memory: Arc<dyn Memory> = Arc::new(slow);
        let regions = vec![(RegionName::from("region-1"), 0, 1 << 30)];
        let reader = reading(&memory, String::from("virtax-m"), regions, For::Last)
            .await
            .expect("a reader");
        let shared = reader.share();
        let seen = Arc::clone(&let_go);
        let (read, ticked) = ticks_while(async move {
            let mut page = [1u8; 8];
            let read = shared.read(0, &mut page).map(|()| page);
            drop(shared);
            drop(reader);
            while seen.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            read
        })
        .await;
        assert_eq!(read.expect("read through it"), [0; 8]);
        assert!(
            ticked >= 100,
            "the runtime went on while the dropped reader was let go: {ticked} ticks"
        );
        assert_eq!(let_go.load(Ordering::SeqCst), 1, "the reader was let go");
    }
}
