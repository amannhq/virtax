use std::time::Duration;

use super::brief;

#[test]
fn a_brief_span_is_a_whole_number_of_milliseconds_or_seconds() {
    assert_eq!(brief("50ms"), Ok(Duration::from_millis(50)));
    assert_eq!(brief("250ms"), Ok(Duration::from_millis(250)));
    assert_eq!(brief("1s"), Ok(Duration::from_secs(1)));
    assert_eq!(brief("0ms"), Ok(Duration::ZERO));
}

#[test]
fn anything_else_is_not_a_brief_span() {
    for word in [
        "",
        "50",
        "ms",
        "1.5s",
        "50m",
        "1h",
        "50MS",
        "-5ms",
        "1s50ms",
        "99999999999999999999ms",
    ] {
        let refused = brief(word).expect_err(word);
        assert!(refused.contains(&format!("'{word}'")), "{refused}");
        assert!(refused.contains("50ms"), "{refused}");
    }
}
