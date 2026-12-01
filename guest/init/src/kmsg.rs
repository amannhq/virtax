use std::io::{self, Write};

use tracing_subscriber::fmt::MakeWriter;

const KMSG: &str = "/dev/kmsg";
const LONGEST: usize = 900;

pub struct Kmsg;

pub struct Line(Vec<u8>);

impl Write for Line {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn record(line: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(line);
    let mut text = text.trim().replace('\n', " ");
    if text.len() > LONGEST {
        let mut end = LONGEST;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    format!("<6>virtax-init: {text}\n").into_bytes()
}

impl Drop for Line {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        if let Ok(mut kmsg) = std::fs::OpenOptions::new().write(true).open(KMSG) {
            let _ = kmsg.write_all(&record(&self.0));
        }
    }
}

impl<'a> MakeWriter<'a> for Kmsg {
    type Writer = Line;

    fn make_writer(&'a self) -> Line {
        Line(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_one_informational_record_of_init() {
        assert_eq!(
            record(b"INFO told: 1 carried\n"),
            b"<6>virtax-init: INFO told: 1 carried\n"
        );
        assert_eq!(record(b"two\nlines\n"), b"<6>virtax-init: two lines\n");
        let long = record("é".repeat(1000).as_bytes());
        assert!(long.len() <= LONGEST + 18);
        assert!(String::from_utf8(long).is_ok());
    }
}
