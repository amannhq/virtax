use std::io;

const LONGEST: usize = 63;

fn can_be(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= LONGEST
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

pub fn chosen<'a>(name: Option<&'a str>, id: &'a str) -> &'a str {
    name.filter(|name| can_be(name)).unwrap_or(id)
}

pub fn set(name: &str) -> io::Result<()> {
    // SAFETY: the pointer and the length describe the bytes of the name.
    match unsafe { libc::sethostname(name.as_ptr().cast(), name.len()) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_can_be_a_host_name_is_the_host_name() {
        assert_eq!(chosen(Some("web-1"), "m-123"), "web-1");
        assert_eq!(chosen(Some(&"a".repeat(63)), "m-123"), "a".repeat(63));
    }

    #[test]
    fn otherwise_the_id_is() {
        assert_eq!(chosen(None, "m-123"), "m-123");
        assert_eq!(chosen(Some(""), "m-123"), "m-123");
        assert_eq!(chosen(Some("my web"), "m-123"), "m-123");
        assert_eq!(chosen(Some("web.example"), "m-123"), "m-123");
        assert_eq!(chosen(Some("café"), "m-123"), "m-123");
        assert_eq!(chosen(Some(&"a".repeat(64)), "m-123"), "m-123");
    }
}
