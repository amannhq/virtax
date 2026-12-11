use super::pool_volumes;
use crate::proto::{PoolStretch, Segment, WorkerPool, segment};
use crate::state::{Pool, PoolSize, PoolSizes, Pools, State};

const SEGMENT: u64 = 64 << 20;

#[test]
fn the_pool_gauge_counts_places_at_the_segment_size_of_the_first_worker_by_name() {
    let mut state = State::from_ordered(
        crate::proto::State::default(),
        [Segment {
            on: String::from("storage-1"),
            at: 0,
            r#use: Some(segment::Use::Sealed(segment::Sealed { layer: None })),
        }],
    );
    let _ = state.put::<PoolSizes>(PoolSize::new(String::from("storage-1"), 1 << 40));
    for (node, size) in [
        ("worker-c", 4 * SEGMENT),
        ("worker-b", 2 * SEGMENT),
        ("worker-a", 0),
    ] {
        let _ = state.put::<Pools>(Pool::new(
            String::from(node),
            WorkerPool {
                stretches: vec![PoolStretch {
                    pool: String::from("storage-1"),
                    from: 0,
                    to: 1 << 30,
                }],
                segment: size,
            },
        ));
    }
    assert_eq!(
        pool_volumes(&state).into_iter().collect::<Vec<_>>(),
        [("storage-1", (1 << 40, 0, 2 * SEGMENT))]
    );
}
