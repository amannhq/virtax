//! Stand-in programs the installer's tests put on a PATH.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Writes `text` to `path` as an executable from a short-lived child
/// process, so that this process never holds the file open for writing: a
/// file written here and then run could be refused as busy (ETXTBSY) while
/// a test running beside this one forks a child that still holds it.
pub fn executable(path: &Path, text: &str) {
    let mut writing = Command::new("sh")
        .arg("-c")
        .arg("cat > \"$1\" && chmod 755 \"$1\"")
        .arg("stub")
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("sh writes the stand-in");
    writing
        .stdin
        .take()
        .expect("the stand-in's text goes in")
        .write_all(text.as_bytes())
        .expect("the stand-in's text is written");
    assert!(
        writing.wait().expect("sh ends").success(),
        "the stand-in {} is written",
        path.display()
    );
}
