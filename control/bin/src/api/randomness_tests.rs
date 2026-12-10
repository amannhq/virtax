use tonic::Code;

use super::{Kind, new_id, random_hex, random_hex_with};

#[test]
fn without_the_system_s_random_bytes_the_call_fails_and_nothing_is_made_from_the_clock() {
    let failed = random_hex_with(32, |_| Err(getrandom::Error::UNSUPPORTED))
        .expect_err("no secret is made without random bytes");
    assert_eq!(failed.code(), Code::Unavailable);
    assert!(
        failed
            .message()
            .starts_with("this node cannot get random bytes from the system"),
        "{}",
        failed.message()
    );
}

#[test]
fn with_them_a_secret_is_their_hex_and_two_are_never_the_same() {
    let given = random_hex_with(4, |bytes| {
        bytes.copy_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
        Ok(())
    })
    .expect("random bytes");
    assert_eq!(given, "deadbeef");
    let one = random_hex(32).expect("the system's random bytes");
    let two = random_hex(32).expect("the system's random bytes");
    assert_eq!(one.len(), 64);
    assert_ne!(one, two);
    assert!(new_id(Kind::Key).expect("an id").starts_with("key_"));
}
