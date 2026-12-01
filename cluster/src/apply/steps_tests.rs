use super::*;

const MIB: u64 = 1 << 20;

fn not_a_step(now: u64, asked: u64, most: u64) -> model::NotAStep {
    a_step(now, asked, most)
        .unwrap_err()
        .decode::<model::NotAStep>()
        .unwrap()
}

#[test]
fn the_most_is_kept_as_whole_steps_of_128_mib_from_what_the_machine_starts_with() {
    assert_eq!(stepped(1024 * MIB, 1088 * MIB), 1024 * MIB);
    assert_eq!(stepped(1024 * MIB, 1152 * MIB), 1152 * MIB);
    assert_eq!(stepped(1024 * MIB, 2047 * MIB), 1920 * MIB);
    assert_eq!(stepped(1000 * MIB, 2000 * MIB), 1896 * MIB);
    assert_eq!(stepped(1024 * MIB, 1024 * MIB), 1024 * MIB);
}

#[test]
fn a_resize_between_steps_is_refused_with_the_nearest_steps() {
    let most = 1536 * MIB;
    assert!(a_step(1024 * MIB, 1152 * MIB, most).is_ok());
    assert!(a_step(1152 * MIB, 1024 * MIB, most).is_ok());
    assert!(a_step(1024 * MIB, 1024 * MIB, most).is_ok());
    let between = not_a_step(1024 * MIB, 1088 * MIB, most);
    assert_eq!(between.below, 1024 * MIB);
    assert_eq!(between.above, Some(1152 * MIB));
    let at_the_top = not_a_step(1024 * MIB, 1500 * MIB, most);
    assert_eq!(at_the_top.below, 1408 * MIB);
    assert_eq!(at_the_top.above, Some(1536 * MIB));
    let over = not_a_step(1024 * MIB, 1450 * MIB, 1408 * MIB);
    assert_eq!(over.below, 1408 * MIB);
    assert_eq!(
        over.above, None,
        "none above when that would be more than its most"
    );
    let shrinking = not_a_step(1152 * MIB, 1100 * MIB, most);
    assert_eq!(shrinking.below, 1024 * MIB);
    assert_eq!(shrinking.above, Some(1152 * MIB));
}
