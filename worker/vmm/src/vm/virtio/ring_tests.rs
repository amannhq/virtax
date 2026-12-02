use virtio_queue::QueueT;
use virtio_queue::mock::MockSplitQueue;
use vm_memory::{Bytes, GuestAddress, GuestMemoryMmap};

use super::reachable;

#[test]
fn a_ring_that_says_more_requests_wait_than_it_holds_is_broken_until_set_up_again() {
    let memory = GuestMemoryMmap::<()>::from_ranges(&[(GuestAddress(0), 0x10000)]).unwrap();
    let mock = MockSplitQueue::new(&memory, 16);
    let mut queue = mock.create_queue::<virtio_queue::Queue>().unwrap();
    assert!(reachable(&mut queue, &memory), "an empty ring is followed");

    memory
        .write_obj(16u16, GuestAddress(mock.avail_addr().0 + 2))
        .unwrap();
    assert!(reachable(&mut queue, &memory), "a full ring is followed");

    memory
        .write_obj(16u16 + 7, GuestAddress(mock.avail_addr().0 + 2))
        .unwrap();
    assert!(
        !reachable(&mut queue, &memory),
        "a ring out of reach is broken"
    );
    assert!(!queue.ready(), "a broken queue is not ready");
    memory
        .write_obj(1u16, GuestAddress(mock.avail_addr().0 + 2))
        .unwrap();
    assert!(
        !reachable(&mut queue, &memory),
        "a broken queue takes nothing, whatever the guest writes next"
    );

    queue.set_ready(true);
    assert!(
        reachable(&mut queue, &memory),
        "a queue set up again is followed"
    );
}
