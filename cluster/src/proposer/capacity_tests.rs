use super::*;

const GIB: u64 = 1 << 30;

fn usage(in_use: Option<u64>) -> crate::proto::Usage {
    crate::proto::Usage {
        cpus: 64,
        memory_total: 512 * GIB,
        memory_in_use: in_use,
        ..Default::default()
    }
}

fn member(in_use: Option<u64>) -> crate::proto::Member {
    crate::proto::Member {
        cpus: Some(64),
        memory_total: Some(512 * GIB),
        memory_in_use: in_use,
        ..Default::default()
    }
}

#[test]
fn memory_in_use_is_recorded_only_when_it_moves_by_more_than_a_little() {
    assert!(
        capacity_told(
            &member(None),
            None,
            &Default::default(),
            "w",
            &usage(Some(GIB))
        )
        .is_some(),
        "first said"
    );
    let little = 512 * GIB / 100;
    assert!(
        capacity_told(
            &member(Some(100 * GIB)),
            None,
            &Default::default(),
            "w",
            &usage(Some(100 * GIB + little))
        )
        .is_none()
    );
    let told = capacity_told(
        &member(Some(100 * GIB)),
        None,
        &Default::default(),
        "w",
        &usage(Some(100 * GIB + little + 1)),
    )
    .unwrap();
    assert_eq!(told.memory_in_use, Some(100 * GIB + little + 1));
    assert!(
        capacity_told(
            &member(Some(GIB)),
            None,
            &Default::default(),
            "w",
            &usage(None)
        )
        .is_none(),
        "nothing said"
    );
    let small = crate::proto::Member {
        memory_total: Some(16 * GIB),
        memory_in_use: Some(GIB),
        ..member(None)
    };
    let small_usage = crate::proto::Usage {
        memory_total: 16 * GIB,
        memory_in_use: Some(2 * GIB),
        ..usage(None)
    };
    assert!(
        capacity_told(&small, None, &Default::default(), "w", &small_usage).is_none(),
        "1 GiB at the least"
    );
}

#[test]
fn a_worker_s_ratio_is_recorded_when_it_says_another() {
    let four = crate::proto::Overcommit {
        most: Some(crate::proto::overcommit::Most::Times(4.0)),
    };
    let told = crate::proto::Usage {
        overcommit: Some(four),
        ..usage(None)
    };
    let recorded = capacity_told(&member(None), None, &Default::default(), "w", &told).unwrap();
    assert_eq!(recorded.overcommit, Some(four));
    let same = crate::proto::Member {
        overcommit: Some(four),
        ..member(None)
    };
    assert!(capacity_told(&same, None, &Default::default(), "w", &told).is_none());
}

#[test]
fn memory_reclaimable_is_recorded_together_with_memory_in_use() {
    let little = 512 * GIB / 100;
    let recorded = crate::proto::Member {
        memory_reclaimable: Some(50 * GIB),
        ..member(Some(100 * GIB))
    };
    let told = |in_use: u64, reclaimable: u64| crate::proto::Usage {
        memory_reclaimable: Some(reclaimable),
        ..usage(Some(in_use))
    };
    assert!(
        capacity_told(
            &recorded,
            None,
            &Default::default(),
            "w",
            &told(100 * GIB, 50 * GIB + little)
        )
        .is_none()
    );
    let moved = capacity_told(
        &recorded,
        None,
        &Default::default(),
        "w",
        &told(100 * GIB + 1, 50 * GIB + little + 1),
    )
    .unwrap();
    assert_eq!(
        moved.memory_in_use,
        Some(100 * GIB + 1),
        "both are recorded"
    );
    assert_eq!(moved.memory_reclaimable, Some(50 * GIB + little + 1));
    let first = capacity_told(
        &member(Some(100 * GIB)),
        None,
        &Default::default(),
        "w",
        &told(100 * GIB, 7 * GIB),
    )
    .unwrap();
    assert_eq!(first.memory_reclaimable, Some(7 * GIB), "first said");
}

#[test]
fn a_worker_s_stretches_of_the_pool_are_recorded_when_they_change() {
    let stretch = crate::proto::PoolStretch {
        pool: String::from("pool-a"),
        from: 0,
        to: 1 << 40,
    };
    let told = crate::proto::Usage {
        pool: vec![stretch.clone()],
        segment: 64 << 20,
        ..usage(None)
    };
    let recorded = capacity_told(&member(None), None, &Default::default(), "w", &told).unwrap();
    assert_eq!((recorded.pool.len(), recorded.segment), (1, 64 << 20));
    let kept = crate::proto::WorkerPool {
        stretches: vec![stretch],
        segment: 64 << 20,
    };
    assert!(capacity_told(&member(None), Some(&kept), &Default::default(), "w", &told).is_none());
}

#[test]
fn memory_put_away_and_its_room_are_recorded_together_when_either_moves() {
    let recorded = crate::proto::Member {
        memory_put_away: Some(10 * GIB),
        put_away_room: Some(100 * GIB),
        ..member(Some(GIB))
    };
    let told = |away: u64, room: u64| crate::proto::Usage {
        memory_put_away: Some(away),
        put_away_room: Some(room),
        ..usage(Some(GIB))
    };
    assert!(
        capacity_told(
            &recorded,
            None,
            &Default::default(),
            "w",
            &told(10 * GIB, 100 * GIB)
        )
        .is_none()
    );
    let moved = capacity_told(
        &recorded,
        None,
        &Default::default(),
        "w",
        &told(10 * GIB, 90 * GIB),
    )
    .unwrap();
    assert_eq!(
        (moved.memory_put_away, moved.put_away_room),
        (Some(10 * GIB), Some(90 * GIB))
    );
    let first = capacity_told(
        &member(Some(GIB)),
        None,
        &Default::default(),
        "w",
        &told(0, 200 * GIB),
    )
    .unwrap();
    assert_eq!(
        (first.memory_put_away, first.put_away_room),
        (Some(0), Some(200 * GIB)),
        "first said"
    );
}
