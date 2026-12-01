use super::*;

#[test]
fn a_signal_is_named_without_sig_in_capitals() {
    for name in [
        "TERM", "KILL", "HUP", "USR1", "WINCH", "PWR", "SYS", "RTMIN", "RTMIN+3", "RTMAX",
        "RTMAX-1", "RTMIN+30",
    ] {
        assert!(a_signal(name), "{name}");
    }
    for name in [
        "SIGTERM", "term", "15", "", "FOO", "RTMIN+0", "RTMIN+31", "RTMIN-3", "RTMAX+1",
        "RTMIN+03", "RTMIN+",
    ] {
        assert!(!a_signal(name), "{name}");
    }
}
