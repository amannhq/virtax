use super::*;

fn talk(a: &mut Bfd, b: &mut Bfd, now: Instant) -> (Option<Change>, Option<Change>) {
    let to_b = a.packet();
    let b_change = b.received(&to_b, now);
    let to_a = b.packet();
    let a_change = a.received(&to_a, now);
    (a_change, b_change)
}

#[test]
fn two_ends_come_up_through_init() {
    let now = Instant::now();
    let (mut a, mut b) = (Bfd::new(1), Bfd::new(2));
    let mut ups = (0, 0);
    for _ in 0..3 {
        let (a_change, b_change) = talk(&mut a, &mut b, now);
        ups.0 += usize::from(a_change == Some(Change::Up));
        ups.1 += usize::from(b_change == Some(Change::Up));
    }
    assert_eq!((a.state(), b.state()), (State::Up, State::Up));
    assert_eq!(ups, (1, 1), "each says up once");
}

#[test]
fn a_peer_that_says_up_does_not_bring_a_down_end_up() {
    let now = Instant::now();
    let mut bfd = Bfd::new(1);
    let peer = Packet {
        diagnostic: 0,
        state: State::Up,
        poll: false,
        fin: false,
        multiplier: 3,
        mine: 9,
        yours: 1,
        min_tx: FAST,
        min_rx: FAST,
    };
    assert_eq!(bfd.received(&peer, now), None);
    assert_eq!(bfd.state(), State::Down);
}

fn up_pair(now: Instant) -> (Bfd, Bfd) {
    let (mut a, mut b) = (Bfd::new(1), Bfd::new(2));
    for _ in 0..3 {
        talk(&mut a, &mut b, now);
    }
    (a, b)
}

#[test]
fn a_link_that_passes_nothing_is_down_after_the_detection_time() {
    let now = Instant::now();
    let (mut a, mut b) = up_pair(now);
    for _ in 0..3 {
        talk(&mut a, &mut b, now);
    }
    assert_eq!(
        a.detection(),
        Duration::from_millis(900),
        "300 ms x 3 once both are fast"
    );
    assert_eq!(a.expired(now + Duration::from_millis(899)), None);
    assert_eq!(
        a.expired(now + Duration::from_millis(900)),
        Some(Change::Down)
    );
    assert_eq!(a.packet().diagnostic, 1, "detection time expired");
    assert_eq!(a.deadline(), None);
}

#[test]
fn a_peer_that_says_down_takes_the_session_down() {
    let now = Instant::now();
    let (mut a, mut b) = up_pair(now);
    let mut down = b.packet();
    down.state = State::Down;
    assert_eq!(a.received(&down, now), Some(Change::Down));
    assert_eq!(a.packet().diagnostic, 3, "neighbor signaled down");
}

#[test]
fn coming_up_polls_for_the_faster_rate_and_a_poll_is_answered_with_final() {
    let now = Instant::now();
    let (mut a, mut b) = (Bfd::new(1), Bfd::new(2));
    while talk(&mut a, &mut b, now).0 != Some(Change::Up) {}
    let from_a = a.packet();
    assert!(from_a.poll, "up: the faster rate is polled for");
    assert_eq!(from_a.min_tx, FAST);
    b.received(&from_a, now);
    assert!(b.must_answer());
    let from_b = b.packet();
    assert!(from_b.fin, "answered with final");
    a.received(&from_b, now);
    assert!(!a.packet().poll, "the poll ends with the final");
}

#[test]
fn the_rate_is_the_slower_of_ours_and_what_the_peer_can_take() {
    let now = Instant::now();
    let mut bfd = Bfd::new(1);
    assert_eq!(bfd.interval(), SLOW, "one a second while not up");
    let peer = Packet {
        diagnostic: 0,
        state: State::Down,
        poll: false,
        fin: false,
        multiplier: 5,
        mine: 9,
        yours: 0,
        min_tx: Duration::from_millis(500),
        min_rx: Duration::from_secs(2),
    };
    bfd.received(&peer, now);
    assert_eq!(bfd.interval(), Duration::from_secs(2));
    assert_eq!(bfd.detection(), Duration::from_millis(2500));
}

#[test]
fn a_packet_is_read_back_as_written_and_a_wrong_one_is_not_read() {
    let packet = Bfd::new(7).packet();
    assert_eq!(Packet::read(&packet.write()), Some(packet));
    let mut wrong = packet.write();
    wrong[0] = 2 << 5;
    assert_eq!(Packet::read(&wrong), None, "another version");
    let mut wrong = packet.write();
    wrong[2] = 0;
    assert_eq!(Packet::read(&wrong), None, "a multiplier of 0");
    assert_eq!(Packet::read(&packet.write()[..20]), None, "too short");
}

#[test]
fn a_packet_for_another_session_is_passed_over() {
    let now = Instant::now();
    let (mut a, mut b) = up_pair(now);
    let mut other = b.packet();
    other.yours = 77;
    other.state = State::Down;
    assert_eq!(a.received(&other, now), None);
    assert_eq!(a.state(), State::Up);
}
