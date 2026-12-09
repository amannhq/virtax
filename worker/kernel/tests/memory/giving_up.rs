//! Giving up a large layer holds up no other machine's work in the module:
//! what it frees is freed with the module's lock released.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use virtax_host_module::{Control, PAGE, Pages, Storage};
use virtax_machine::Bytes;

use crate::common::{Base, PAGES, base_page, free_memory, layer, own};

const MIB: u64 = 1 << 20;

/// Pages to hand in, made once: making them is slow in a test built without
/// optimisation, and would be counted as the hand-in's own time.
fn chunk() -> &'static [u8] {
    static CHUNK: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    CHUNK.get_or_init(|| (0..4 * MIB / PAGE).flat_map(base_page).collect())
}

/// A received layer of `bytes`, every page written through the storage
/// device by four writers at once, and finished.
fn received(
    control: &Control,
    storage: &Storage,
    name: &str,
    bytes: u64,
) -> virtax_host_module::MemoryLayerName {
    let made = layer(name);
    control
        .receive(&made, Bytes(bytes))
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let incoming = storage
        .incoming(&made)
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let data = chunk();
    let chunk = data.len() as u64;
    let writers = 4u64;
    std::thread::scope(|scope| {
        for writer in 0..writers {
            let incoming = &incoming;
            scope.spawn(move || {
                let mut at = writer * chunk;
                while at < bytes {
                    let length = chunk.min(bytes - at) as usize;
                    incoming
                        .write(at, &data[..length])
                        .expect("the test machine can do this");
                    at += writers * chunk;
                }
            });
        }
    });
    incoming.finish().expect("the test machine can do this");
    made
}

/// What is given up beside other work: a received layer forgotten, or a
/// region whose own layer holds every page removed.
#[derive(Clone, Copy)]
enum Large {
    Layer,
    Region,
}

/// How long the slowest of each of `beside`'s operations took while a layer
/// of `bytes` was given up, and how long the give-up took.
fn beside_a_forget(
    bytes: u64,
    large: Large,
    beside: &mut [(&str, &mut dyn FnMut())],
) -> (Duration, Vec<(String, Duration, u32)>) {
    let control = Control::open().expect("the test machine can do this");
    let storage = Storage::open().expect("the test machine can do this");
    let run = std::process::id();
    let given_up: Box<dyn FnOnce(&Control) + Send> = match large {
        Large::Layer => {
            let layer = received(&control, &storage, &format!("given-up-{run}"), bytes);
            Box::new(move |control: &Control| {
                assert_eq!(
                    control
                        .forget(&layer)
                        .expect("the test machine can do this"),
                    Ok(layer.clone())
                );
            })
        }
        Large::Region => {
            let region = control
                .create(Bytes(bytes), &[], &own())
                .expect("the test machine can do this")
                .expect("the test machine can do this");
            let data = chunk();
            let mut at = 0;
            while at < bytes {
                let length = (data.len() as u64).min(bytes - at) as usize;
                assert!(
                    control
                        .write(&region.name, Bytes(at), &data[..length])
                        .expect("the test machine can do this")
                        .is_ok()
                );
                at += length as u64;
            }
            Box::new(move |control: &Control| {
                assert!(
                    control
                        .remove(&region.name)
                        .expect("the test machine can do this")
                        .is_ok()
                );
            })
        }
    };
    let forgetting = AtomicBool::new(false);
    let forgot = AtomicBool::new(false);
    let mut took = Duration::ZERO;
    let mut slowest: Vec<(String, Duration, u32)> = beside
        .iter()
        .map(|(what, _)| ((*what).to_owned(), Duration::ZERO, 0))
        .collect();
    std::thread::scope(|scope| {
        let (control, forgetting, forgot, took) = (&control, &forgetting, &forgot, &mut took);
        scope.spawn(move || {
            while !forgetting.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
            let started = Instant::now();
            given_up(control);
            *took = started.elapsed();
            forgot.store(true, Ordering::Release);
        });
        for (_, operation) in beside.iter_mut() {
            operation();
        }
        forgetting.store(true, Ordering::Release);
        std::thread::sleep(Duration::from_millis(2));
        while !forgot.load(Ordering::Acquire) {
            for ((_, operation), (_, most, count)) in beside.iter_mut().zip(slowest.iter_mut()) {
                let started = Instant::now();
                operation();
                *most = (*most).max(started.elapsed());
                *count += 1;
            }
        }
    });
    (took, slowest)
}

/// While a large layer is given up, another region is made and removed, a
/// layer is handed in, a region is frozen, and a region's pages are read and
/// written: none of them waits for the forget, which frees the large layer's
/// pages with the module's lock released.
#[test]
#[ignore = "needs root and the host module loaded"]
fn giving_up_a_large_layer_holds_up_no_other_machines_work_in_the_module() {
    let control = Control::open().expect("the test machine can do this");
    let storage = Storage::open().expect("the test machine can do this");
    let bytes = (free_memory() / 3).min(2048 * MIB) / MIB * MIB;
    let _ = chunk();
    let base = Base::imported(&control, "beside-forget", PAGES);
    let run = std::process::id();
    let writable = control
        .create(
            Bytes(PAGES * PAGE),
            std::slice::from_ref(&base.layer),
            &own(),
        )
        .expect("the test machine can do this")
        .expect("the test machine can do this");
    let mut made = 0u64;
    let mut make_and_remove = || {
        let region = control
            .create(
                Bytes(PAGES * PAGE),
                std::slice::from_ref(&base.layer),
                &own(),
            )
            .expect("the test machine can do this")
            .expect("the test machine can do this");
        assert!(
            control
                .remove(&region.name)
                .expect("the test machine can do this")
                .is_ok()
        );
    };
    let mut hand_in = || {
        made += 1;
        let small = received(&control, &storage, &format!("handed-{run}-{made}"), MIB);
        assert!(
            control
                .forget(&small)
                .expect("the test machine can do this")
                .is_ok()
        );
    };
    let mut freeze = || {
        let region = control
            .create(
                Bytes(PAGES * PAGE),
                std::slice::from_ref(&base.layer),
                &own(),
            )
            .expect("the test machine can do this")
            .expect("the test machine can do this");
        let frozen = control
            .freeze(&region.name, &own())
            .expect("the test machine can do this")
            .expect("the test machine can do this");
        assert!(
            control
                .remove(&frozen.name)
                .expect("the test machine can do this")
                .is_ok()
        );
        if let Some(virtax_host_module::Under::Shared(layer)) = frozen.chain.under.last() {
            assert!(
                control
                    .forget(layer)
                    .expect("the test machine can do this")
                    .is_ok()
            );
        }
    };
    let mut into = vec![0u8; (PAGES * PAGE) as usize];
    let page = base_page(7);
    let mut read_and_write = || {
        assert!(
            control
                .write(&writable.name, Bytes(3 * PAGE), &page)
                .expect("the test machine can do this")
                .is_ok()
        );
        assert!(
            control
                .read(
                    &writable.name,
                    Pages {
                        from: Bytes(0),
                        size: Bytes(PAGES * PAGE)
                    },
                    &mut into
                )
                .expect("the test machine can do this")
                .is_ok()
        );
    };
    let mut each: [(&str, &mut dyn FnMut()); 4] = [
        ("a region made and removed", &mut make_and_remove),
        ("a layer handed in", &mut hand_in),
        ("a region frozen", &mut freeze),
        ("a region's pages written and read", &mut read_and_write),
    ];
    for (what, operation) in &mut each {
        for large in [Large::Layer, Large::Region] {
            let (took, slowest) = beside_a_forget(bytes, large, &mut [(what, &mut **operation)]);
            let (_, most, count) = &slowest[0];
            let given_up = match large {
                Large::Layer => "a layer",
                Large::Region => "a region's own layer",
            };
            println!(
                "virtax-try: {given_up} of {} MiB was given up in {:.1} ms; beside it, {what}: the slowest of {count} took {:.2} ms",
                bytes / MIB,
                took.as_secs_f64() * 1000.0,
                most.as_secs_f64() * 1000.0
            );
            assert!(
                took >= Duration::from_millis(20),
                "the forget of {} MiB must take long enough to tell: {took:?}",
                bytes / MIB
            );
            assert!(*count > 0, "{what} ran beside the forget");
            assert!(
                *most < took / 3,
                "{what} waited {most:?} while the give-up took {took:?}: it waited for it"
            );
        }
    }
    assert!(
        control
            .remove(&writable.name)
            .expect("the test machine can do this")
            .is_ok()
    );
    base.forgotten(&control);
}
