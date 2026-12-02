use std::io::{self, Write};

use tracing_subscriber::fmt::MakeWriter;

const KMSG: &str = "/dev/kmsg";
const LONGEST: usize = 900;

pub struct Kmsg;

/// The kernel log's priority of a record: an error is the kernel's error and
/// a warning its warning, so that they reach the machine's console while it
/// boots quiet; everything else is informational, as it always was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Priority(u8);

impl Priority {
    pub const INFO: Self = Self(6);

    pub fn of(level: &tracing::Level) -> Self {
        match *level {
            tracing::Level::ERROR => Self(3),
            tracing::Level::WARN => Self(4),
            _ => Self::INFO,
        }
    }
}

pub struct Line(Vec<u8>, Priority);

impl Write for Line {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn record(line: &[u8], priority: Priority) -> Vec<u8> {
    let text = String::from_utf8_lossy(line);
    let mut text = text.trim().replace('\n', " ");
    if text.len() > LONGEST {
        let mut end = LONGEST;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    format!("<{}>virtax-init: {text}\n", priority.0).into_bytes()
}

impl Drop for Line {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        if let Ok(mut kmsg) = std::fs::OpenOptions::new().write(true).open(KMSG) {
            let _ = kmsg.write_all(&record(&self.0, self.1));
        }
    }
}

impl<'a> MakeWriter<'a> for Kmsg {
    type Writer = Line;

    fn make_writer(&'a self) -> Line {
        Line(Vec::new(), Priority::INFO)
    }

    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> Line {
        Line(Vec::new(), Priority::of(meta.level()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_one_informational_record_of_init() {
        assert_eq!(
            record(b"INFO told: 1 carried\n", Priority::INFO),
            b"<6>virtax-init: INFO told: 1 carried\n"
        );
        assert_eq!(
            record(b"two\nlines\n", Priority::INFO),
            b"<6>virtax-init: two lines\n"
        );
        let long = record("é".repeat(1000).as_bytes(), Priority::INFO);
        assert!(long.len() <= LONGEST + 18);
        assert!(String::from_utf8(long).is_ok());
    }

    #[test]
    fn an_error_and_a_warning_are_the_kernel_s_error_and_warning_and_the_rest_informational() {
        assert_eq!(
            record(
                b"ERROR the command failed\n",
                Priority::of(&tracing::Level::ERROR)
            ),
            b"<3>virtax-init: ERROR the command failed\n"
        );
        assert_eq!(
            record(
                b"WARN a variable is not set\n",
                Priority::of(&tracing::Level::WARN)
            ),
            b"<4>virtax-init: WARN a variable is not set\n"
        );
        for level in [
            tracing::Level::INFO,
            tracing::Level::DEBUG,
            tracing::Level::TRACE,
        ] {
            assert_eq!(Priority::of(&level), Priority::INFO);
        }
    }
}
