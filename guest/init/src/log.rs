use std::collections::VecDeque;
use std::io;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use tokio::sync::broadcast;
use virtax_init_proto::init::{Line, Stream};

pub const KEPT: usize = 10_000;
pub const LONGEST: usize = 16 * 1024;

pub struct Log {
    lines: Mutex<VecDeque<Line>>,
    written: broadcast::Sender<Line>,
}

impl Log {
    pub fn new(kept: Vec<Line>) -> Arc<Self> {
        let mut lines: VecDeque<Line> = kept.into();
        while lines.len() > KEPT {
            lines.pop_front();
        }
        Arc::new(Self {
            lines: Mutex::new(lines),
            written: broadcast::channel(1024).0,
        })
    }

    pub fn write(&self, stream: Stream, text: &[u8]) {
        let line = Line {
            at: Some(prost_types::Timestamp::from(SystemTime::now())),
            stream: stream.into(),
            line: String::from_utf8_lossy(text).into_owned(),
        };
        tracing::debug!(?stream, line = %line.line, "the command wrote");
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == KEPT {
            lines.pop_front();
        }
        lines.push_back(line.clone());
        let _ = self.written.send(line);
    }

    pub fn read(&self, tail: Option<u64>) -> (Vec<Line>, broadcast::Receiver<Line>) {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        let skip = tail
            .and_then(|tail| usize::try_from(tail).ok())
            .map_or(0, |tail| lines.len().saturating_sub(tail));
        (
            lines.iter().skip(skip).cloned().collect(),
            self.written.subscribe(),
        )
    }

    pub fn kept(&self) -> Vec<Line> {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }
}

pub fn pump(
    log: Arc<Log>,
    stream: Stream,
    from: OwnedFd,
) -> io::Result<tokio::task::JoinHandle<()>> {
    let from = crate::channel::own(from)?;
    Ok(tokio::spawn(async move {
        let mut pending = Vec::new();
        let mut buffer = vec![0u8; 8192];
        loop {
            match crate::channel::read(&from, &mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    pending.extend_from_slice(buffer.get(..read).unwrap_or_default());
                    while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                        let line: Vec<u8> = pending.drain(..=end).collect();
                        log.write(stream, line.get(..end).unwrap_or_default());
                    }
                    while pending.len() >= LONGEST {
                        let line: Vec<u8> = pending.drain(..LONGEST).collect();
                        log.write(stream, &line);
                    }
                }
            }
        }
        if !pending.is_empty() {
            log.write(stream, &pending);
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_keeps_the_last_lines_and_tails_them() {
        let log = Log::new(Vec::new());
        for number in 0..KEPT + 5 {
            log.write(Stream::Output, number.to_string().as_bytes());
        }
        let (all, _) = log.read(None);
        assert_eq!(all.len(), KEPT);
        assert_eq!(all.first().map(|line| line.line.as_str()), Some("5"));
        let (last, _) = log.read(Some(2));
        let last: Vec<_> = last.into_iter().map(|line| line.line).collect();
        assert_eq!(last, vec![(KEPT + 3).to_string(), (KEPT + 4).to_string()]);
    }

    #[test]
    fn a_follower_gets_what_is_written_after_it_read() {
        let log = Log::new(Vec::new());
        log.write(Stream::Output, b"before");
        let (before, mut after) = log.read(None);
        log.write(Stream::Errors, b"after");
        assert_eq!(before.len(), 1);
        let line = after.try_recv().unwrap();
        assert_eq!(line.line, "after");
        assert_eq!(line.stream, i32::from(Stream::Errors));
    }
}
