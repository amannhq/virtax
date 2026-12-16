use std::net::{Ipv4Addr, Ipv6Addr};

use super::*;
use crate::wire::RouterAddress;

use crate::testing::Fake;

fn block(text: &str) -> Ipv4Net {
    text.parse().expect("a block")
}

fn hops(index: u32) -> Hops {
    Hops::from([(index, Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))])
}

fn ways(last: u8) -> BTreeSet<Reaching> {
    BTreeSet::from([Reaching {
        endpoint: Ipv4Addr::new(10, 255, 0, last),
        router: RouterAddress::new([2, 0, 0, 0, 0, last]),
    }])
}

fn vni() -> Vni {
    Vni::new(1001).expect("a VNI")
}

#[test]
fn what_the_last_run_left_is_read_back_and_kept_until_removing_is_allowed() {
    let table = Fake::<Ipv4Net, Hops>::default();
    let learned = Fake::<(Vni, Ipv4Net), BTreeSet<Reaching>>::default();
    table
        .held
        .borrow_mut()
        .insert(block("10.255.0.1/32"), hops(4));
    table
        .held
        .borrow_mut()
        .insert(block("10.255.0.99/32"), hops(4));
    learned
        .held
        .borrow_mut()
        .insert((vni(), block("10.60.1.0/24")), ways(1));
    let mut reconciler = Reconciler::new(table.clone(), learned.clone()).expect("read back");
    assert!(reconciler.found_from_before());
    let wanted = Wanted {
        endpoints: BTreeMap::from([
            (block("10.255.0.1/32"), hops(4)),
            (block("10.255.0.11/32"), hops(5)),
        ]),
        learned: BTreeMap::new(),
    };
    let applied = reconciler.apply(&wanted, Removing::Held, &both());
    assert_eq!(
        applied,
        Applied {
            put: 1,
            taken: 0,
            failed: 0,
            crowded: 0,
        },
        "only what is missing is put; nothing is taken"
    );
    assert!(
        table.held.borrow().contains_key(&block("10.255.0.99/32")),
        "kept while removing is held"
    );
    assert_eq!(learned.held.borrow().len(), 1, "learned kept too");
    let applied = reconciler.apply(&wanted, Removing::Allowed, &both());
    assert_eq!(
        applied,
        Applied {
            put: 0,
            taken: 2,
            failed: 0,
            crowded: 0,
        }
    );
    assert_eq!(
        table.held.borrow().keys().copied().collect::<Vec<_>>(),
        [block("10.255.0.1/32"), block("10.255.0.11/32")]
    );
    assert!(learned.held.borrow().is_empty());
}

#[test]
fn one_refused_entry_neither_stops_the_others_nor_is_forgotten() {
    let table = Fake::<Ipv4Net, Hops>::default();
    let learned = Fake::<(Vni, Ipv4Net), BTreeSet<Reaching>>::default();
    table.refused.borrow_mut().insert(block("10.255.0.1/32"));
    let mut reconciler = Reconciler::new(table.clone(), learned.clone()).expect("read back");
    assert!(!reconciler.found_from_before());
    let wanted = Wanted {
        endpoints: BTreeMap::from([
            (block("10.255.0.1/32"), hops(4)),
            (block("10.255.0.11/32"), hops(4)),
        ]),
        learned: BTreeMap::from([((vni(), block("10.60.1.0/24")), ways(1))]),
    };
    assert_eq!(
        reconciler.apply(&wanted, Removing::Allowed, &both()),
        Applied {
            put: 2,
            taken: 0,
            failed: 1,
            crowded: 0,
        }
    );
    table.refused.borrow_mut().clear();
    assert_eq!(
        reconciler.apply(&wanted, Removing::Allowed, &both()),
        Applied {
            put: 1,
            taken: 0,
            failed: 0,
            crowded: 0,
        },
        "tried again"
    );
}

#[test]
fn after_a_restart_removing_waits_for_every_switch_or_the_time_asked_for() {
    let now = Instant::now();
    let patience = Duration::from_secs(u64::from(RESTART_TIME));
    let mut fresh = Gate::new(false, now);
    assert_eq!(fresh.removing(now, false), Removing::Allowed);
    let mut restarted = Gate::new(true, now);
    assert_eq!(restarted.removing(now, false), Removing::Held);
    assert_eq!(
        restarted.removing(now + Duration::from_secs(10), true),
        Removing::Allowed,
        "every switch said all"
    );
    assert_eq!(
        restarted.removing(now + Duration::from_secs(11), false),
        Removing::Allowed,
        "and stays open"
    );
    let mut silent = Gate::new(true, now);
    assert_eq!(
        silent.removing(now + Duration::from_secs(119), false),
        Removing::Held
    );
    assert_eq!(
        silent.removing(now + patience, false),
        Removing::Allowed,
        "a link that never comes back"
    );
}

fn two_hops() -> Hops {
    hops(4).union(&hops(5)).copied().collect()
}

fn both() -> BTreeSet<u32> {
    BTreeSet::from([4, 5])
}

#[test]
fn while_removing_is_held_a_route_held_stays_as_it_is_and_only_what_is_missing_is_added() {
    let table = Fake::<Ipv4Net, Hops>::default();
    let learned = Fake::<(Vni, Ipv4Net), BTreeSet<Reaching>>::default();
    table
        .held
        .borrow_mut()
        .insert(block("10.255.0.1/32"), hops(5));
    learned
        .held
        .borrow_mut()
        .insert((vni(), block("10.60.1.0/24")), ways(1));
    let mut reconciler = Reconciler::new(table.clone(), learned.clone()).expect("read back");
    let wanted = Wanted {
        endpoints: BTreeMap::from([
            (block("10.255.0.1/32"), hops(4)),
            (block("10.255.0.11/32"), hops(4)),
        ]),
        learned: BTreeMap::from([((vni(), block("10.60.1.0/24")), ways(2))]),
    };
    reconciler.apply(&wanted, Removing::Held, &both());
    assert_eq!(
        table.held.borrow()[&block("10.255.0.1/32")],
        hops(5),
        "the shorter way kept from before is not joined by the longer one"
    );
    assert_eq!(
        table.held.borrow()[&block("10.255.0.11/32")],
        hops(4),
        "added"
    );
    assert_eq!(
        learned.held.borrow()[&(vni(), block("10.60.1.0/24"))],
        ways(1)
    );
    reconciler.apply(&wanted, Removing::Allowed, &both());
    assert_eq!(table.held.borrow()[&block("10.255.0.1/32")], hops(4));
    assert_eq!(
        learned.held.borrow()[&(vni(), block("10.60.1.0/24"))],
        ways(2)
    );
}

#[test]
fn while_removing_is_held_a_way_over_a_link_that_stops_carrying_goes_at_once() {
    let table = Fake::<Ipv4Net, Hops>::default();
    table
        .held
        .borrow_mut()
        .insert(block("10.255.0.1/32"), hops(5));
    table
        .held
        .borrow_mut()
        .insert(block("10.255.0.2/32"), two_hops());
    let mut reconciler = Reconciler::new(
        table.clone(),
        Fake::<(Vni, Ipv4Net), BTreeSet<Reaching>>::default(),
    )
    .expect("read back");
    let wanted = Wanted {
        endpoints: BTreeMap::from([(block("10.255.0.1/32"), hops(4))]),
        learned: BTreeMap::new(),
    };
    reconciler.apply(&wanted, Removing::Held, &BTreeSet::from([4]));
    assert_eq!(
        table.held.borrow()[&block("10.255.0.1/32")],
        hops(4),
        "its only way was over link 5: the wanted one takes its place"
    );
    assert_eq!(
        table.held.borrow()[&block("10.255.0.2/32")],
        hops(4),
        "held but no longer heard: the way over link 5 goes"
    );
}

#[test]
fn what_the_kernel_lost_is_put_again_once_read_again() {
    let table = Fake::<Ipv4Net, Hops>::default();
    let learned = Fake::<(Vni, Ipv4Net), BTreeSet<Reaching>>::default();
    let mut reconciler = Reconciler::new(table.clone(), learned.clone()).expect("read back");
    let wanted = Wanted {
        endpoints: BTreeMap::from([(block("10.255.0.1/32"), hops(4))]),
        learned: BTreeMap::from([((vni(), block("10.60.1.0/24")), ways(1))]),
    };
    reconciler.apply(&wanted, Removing::Allowed, &both());
    table.held.borrow_mut().clear();
    learned.held.borrow_mut().clear();
    assert_eq!(reconciler.apply(&wanted, Removing::Allowed, &both()).put, 0);
    reconciler.refresh().expect("read again");
    assert_eq!(reconciler.apply(&wanted, Removing::Allowed, &both()).put, 2);
    assert!(table.held.borrow().contains_key(&block("10.255.0.1/32")));
    assert_eq!(learned.held.borrow().len(), 1);
}

#[test]
fn a_full_map_is_counted_and_tried_again() {
    let table = Fake::<Ipv4Net, Hops>::default();
    let learned = Fake::<(Vni, Ipv4Net), BTreeSet<Reaching>>::default();
    let key = (vni(), block("10.60.1.0/24"));
    learned.refused.borrow_mut().insert(key);
    let mut reconciler = Reconciler::new(table, learned.clone()).expect("read back");
    let wanted = Wanted {
        endpoints: BTreeMap::new(),
        learned: BTreeMap::from([(key, ways(1))]),
    };
    assert_eq!(
        reconciler.apply(&wanted, Removing::Allowed, &both()).failed,
        1
    );
    assert_eq!(
        reconciler.apply(&wanted, Removing::Allowed, &both()).failed,
        1
    );
    learned.refused.borrow_mut().clear();
    assert_eq!(reconciler.apply(&wanted, Removing::Allowed, &both()).put, 1);
}

#[test]
fn more_endpoints_than_a_way_holds_keep_the_first_and_are_counted() {
    let learned = Fake::<(Vni, Ipv4Net), BTreeSet<Reaching>>::default();
    let mut reconciler =
        Reconciler::new(Fake::<Ipv4Net, Hops>::default(), learned.clone()).expect("read back");
    let many: BTreeSet<Reaching> = (1..=10).flat_map(ways).collect();
    let key = (vni(), block("10.60.1.0/24"));
    let wanted = Wanted {
        endpoints: BTreeMap::new(),
        learned: BTreeMap::from([(key, many.clone())]),
    };
    let applied = reconciler.apply(&wanted, Removing::Allowed, &both());
    assert_eq!((applied.put, applied.crowded), (1, 1));
    assert_eq!(
        learned.held.borrow()[&key],
        many.into_iter().take(MOST_WAYS).collect()
    );
    assert_eq!(
        reconciler.apply(&wanted, Removing::Allowed, &both()),
        Applied::default(),
        "said once, not on every pass"
    );
}

#[test]
fn a_learned_map_found_anew_is_written_whole_again() {
    let learned = Fake::<(Vni, Ipv4Net), BTreeSet<Reaching>>::default();
    let mut reconciler =
        Reconciler::new(Fake::<Ipv4Net, Hops>::default(), learned.clone()).expect("read back");
    let key = (vni(), block("10.60.1.0/24"));
    let wanted = Wanted {
        endpoints: BTreeMap::new(),
        learned: BTreeMap::from([(key, ways(1))]),
    };
    reconciler.apply(&wanted, Removing::Allowed, &both());
    learned.held.borrow_mut().clear();
    learned.renew.set(crate::testing::Renew::Other);
    reconciler.renew();
    assert_eq!(reconciler.apply(&wanted, Removing::Allowed, &both()).put, 1);
    assert_eq!(
        learned.held.borrow()[&key],
        ways(1),
        "written to the new map"
    );
}

#[tokio::test(start_paused = true)]
async fn a_learned_map_of_another_shape_is_said_again_each_minute_while_it_lasts() {
    let learned = Fake::<(Vni, Ipv4Net), BTreeSet<Reaching>>::default();
    let mut reconciler =
        Reconciler::new(Fake::<Ipv4Net, Hops>::default(), learned.clone()).expect("read back");
    learned.renew.set(crate::testing::Renew::OfAnotherShape);
    reconciler.renew();
    reconciler.renew();
    assert_eq!(reconciler.map_said, 1, "said once within the minute");
    tokio::time::advance(Duration::from_secs(61)).await;
    reconciler.renew();
    assert_eq!(
        reconciler.map_said, 2,
        "and again a minute on, while it lasts"
    );
}

#[test]
fn a_learned_map_found_anew_that_cannot_be_read_is_written_whole() {
    let learned = Fake::<(Vni, Ipv4Net), BTreeSet<Reaching>>::default();
    let mut reconciler =
        Reconciler::new(Fake::<Ipv4Net, Hops>::default(), learned.clone()).expect("read back");
    let key = (vni(), block("10.60.1.0/24"));
    let wanted = Wanted {
        endpoints: BTreeMap::new(),
        learned: BTreeMap::from([(key, ways(1))]),
    };
    reconciler.apply(&wanted, Removing::Allowed, &both());
    learned.held.borrow_mut().clear();
    learned.renew.set(crate::testing::Renew::OtherUnreadable);
    reconciler.renew();
    assert_eq!(reconciler.apply(&wanted, Removing::Allowed, &both()).put, 1);
}
