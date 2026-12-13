use std::borrow::Cow;
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    Cell,
    Line,
    Text,
    Stream,
}

impl Kept {
    fn keeps(self, character: char) -> bool {
        match self {
            Self::Cell => false,
            Self::Line => character == '\t',
            Self::Text => matches!(character, '\t' | '\n'),
            Self::Stream => matches!(character, '\t' | '\n' | '\r'),
        }
    }

    fn escapes(self, character: char) -> bool {
        character.is_control() && !self.keeps(character)
    }
}

pub fn inert(text: &str, kept: Kept) -> Cow<'_, str> {
    if !text.chars().any(|character| kept.escapes(character)) {
        return Cow::Borrowed(text);
    }
    let mut shown = String::with_capacity(text.len() + 8);
    for character in text.chars() {
        push(&mut shown, character, kept);
    }
    Cow::Owned(shown)
}

fn push(shown: &mut String, character: char, kept: Kept) {
    if !kept.escapes(character) {
        shown.push(character);
        return;
    }
    let code = u32::from(character);
    let _ = match code {
        0..=0x7f => write!(shown, "\\x{code:02x}"),
        _ => write!(shown, "\\u{{{code:x}}}"),
    };
}

fn push_byte(shown: &mut String, byte: u8) {
    let _ = write!(shown, "\\x{byte:02x}");
}

#[derive(Debug, Default)]
pub struct InertStream {
    pending: Vec<u8>,
}

impl InertStream {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut joined = std::mem::take(&mut self.pending);
        joined.extend_from_slice(bytes);
        let mut shown = String::with_capacity(joined.len());
        let mut rest = joined.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    shown.push_str(&inert(text, Kept::Stream));
                    break;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    shown.push_str(&inert(
                        std::str::from_utf8(valid).unwrap_or_default(),
                        Kept::Stream,
                    ));
                    let Some(length) = error.error_len() else {
                        self.pending = after.to_vec();
                        break;
                    };
                    let (bad, next) = after.split_at(length);
                    for byte in bad {
                        push_byte(&mut shown, *byte);
                    }
                    rest = next;
                }
            }
        }
        shown.into_bytes()
    }

    pub fn end(&mut self) -> Vec<u8> {
        let mut shown = String::new();
        for byte in std::mem::take(&mut self.pending) {
            push_byte(&mut shown, byte);
        }
        shown.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_text_is_left_as_it_is() {
        let text = "web-1  running café ✓ 10.0.0.7";
        assert!(matches!(inert(text, Kept::Cell), Cow::Borrowed(_)));
        assert_eq!(inert("two\nlines\ttab", Kept::Text), "two\nlines\ttab");
    }

    #[test]
    fn escape_osc_dcs_and_c1_are_written_as_visible_escapes() {
        let title = "\x1b]0;owned\x07";
        assert_eq!(inert(title, Kept::Cell), "\\x1b]0;owned\\x07");
        assert_eq!(
            inert("\x1b]52;c;aGk=\x1b\\", Kept::Line),
            "\\x1b]52;c;aGk=\\x1b\\"
        );
        assert_eq!(inert("\x1bPq#0\x1b\\", Kept::Text), "\\x1bPq#0\\x1b\\");
        assert_eq!(
            inert("a\u{9b}31mb\u{9d}x", Kept::Stream),
            "a\\u{9b}31mb\\u{9d}x"
        );
        assert_eq!(inert("del\x7f", Kept::Stream), "del\\x7f");
    }

    #[test]
    fn each_view_keeps_only_its_own_whitespace() {
        let text = "a\tb\nc\rd";
        assert_eq!(inert(text, Kept::Cell), "a\\x09b\\x0ac\\x0dd");
        assert_eq!(inert(text, Kept::Line), "a\tb\\x0ac\\x0dd");
        assert_eq!(inert(text, Kept::Text), "a\tb\nc\\x0dd");
        assert_eq!(inert(text, Kept::Stream), text);
    }

    #[test]
    fn a_stream_holds_a_character_cut_between_chunks_and_escapes_bytes_that_are_no_text() {
        let mut stream = InertStream::default();
        let check = "✓".as_bytes();
        let mut shown = stream.feed(&[b'o', b'k', check[0]]);
        shown.extend(stream.feed(&[check[1], check[2], 0x1b, b']', 0xff, b'\n']));
        shown.extend(stream.feed(&[0xc2]));
        shown.extend(stream.end());
        assert_eq!(String::from_utf8_lossy(&shown), "ok✓\\x1b]\\xff\n\\xc2");
    }
}
