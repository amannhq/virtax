use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use virtax_cluster::repository::Repository;
use virtax_control_api::cluster::Event;

use crate::api::now;

const KEPT: usize = 50_000;

#[derive(Default)]
struct Kept {
    events: VecDeque<Event>,
    upto: u64,
}

pub struct Log {
    kept: Mutex<Kept>,
    latest: watch::Sender<u64>,
}

impl Default for Log {
    fn default() -> Self {
        Self {
            kept: Mutex::default(),
            latest: watch::Sender::new(0),
        }
    }
}

impl Log {
    pub fn upto(&self) -> u64 {
        self.kept.lock().map_or(0, |kept| kept.upto)
    }

    pub fn since(&self, after: u64) -> (Vec<Event>, u64) {
        let Ok(kept) = self.kept.lock() else {
            return (Vec::new(), after);
        };
        let start = kept.events.partition_point(|event| event.at <= after);
        let events = kept.events.range(start..).cloned().collect();
        (events, kept.upto.max(after))
    }

    pub fn watch(&self) -> watch::Receiver<u64> {
        self.latest.subscribe()
    }

    fn add(&self, at: u64, events: Vec<Event>) {
        if let Ok(mut kept) = self.kept.lock() {
            kept.events.extend(events);
            let over = kept.events.len().saturating_sub(KEPT);
            kept.events.drain(..over);
            kept.upto = at;
        }
        self.latest.send_replace(at);
    }

    pub async fn record(self: Arc<Self>, repository: Arc<Repository>, stop: CancellationToken) {
        let (mut position, mut before) = repository.agreed();
        self.add(position.0, Vec::new());
        loop {
            let found = tokio::select! {
                () = stop.cancelled() => return,
                found = repository.until(|_| {
                    let (at, state) = repository.agreed();
                    (at > position).then_some((at, state))
                }) => found,
            };
            let Some((at, after)) = found else {
                return;
            };
            let time = now();
            let events = crate::cluster::differences(&before, &after)
                .into_iter()
                .map(|what| Event {
                    at: at.0,
                    time: Some(time),
                    what: Some(what),
                })
                .collect();
            self.add(at.0, events);
            position = at;
            before = after;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at: u64) -> Event {
        Event {
            at,
            time: None,
            what: None,
        }
    }

    #[test]
    fn what_happened_after_a_position_is_given_in_order() {
        let log = Log::default();
        log.add(3, Vec::new());
        log.add(5, vec![event(5), event(5)]);
        log.add(8, vec![event(8)]);
        let (all, upto) = log.since(3);
        assert_eq!(
            all.iter().map(|event| event.at).collect::<Vec<_>>(),
            [5, 5, 8]
        );
        assert_eq!(upto, 8);
        let (later, _) = log.since(5);
        assert_eq!(later.iter().map(|event| event.at).collect::<Vec<_>>(), [8]);
        assert!(log.since(8).0.is_empty());
        assert_eq!(log.since(9).1, 9);
    }
}
