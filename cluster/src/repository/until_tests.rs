use std::sync::mpsc;
use std::time::Duration;

use super::*;
use crate::raft::Shared;

/// Runs `until` with `ask` on a thread of its own and waits for its answer
/// at most `patience`: a question that waits forever fails the test rather
/// than hanging it.
fn answered<T: Send + 'static>(
    shared: &Arc<Shared>,
    mut ask: impl FnMut(&Arc<Shared>, &Repository, &State) -> Option<T> + Send + 'static,
    patience: Duration,
) -> Option<Option<T>> {
    let shared = Arc::clone(shared);
    let repository = Repository::new(Some(Arc::clone(&shared)), "w1");
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let answer = runtime.block_on(repository.until(|state| ask(&shared, &repository, state)));
        let _ = done.send(answer);
    });
    finished.recv_timeout(patience).ok()
}

/// `until`'s question may hand readers a newer state itself, as the machine
/// does while another reader asks: were the watch held while it asks, the
/// question would wait for the watch forever, and so would every reader
/// after it.
#[test]
fn a_question_runs_with_the_watch_let_go() {
    let shared = Arc::new(Shared::holding(State::default()));
    let answer = answered(
        &shared,
        |shared, repository, state| {
            shared.hand(2, state.clone());
            Some(repository.agreed().0)
        },
        Duration::from_secs(10),
    );
    assert_eq!(
        answer,
        Some(Some(Position(2))),
        "the question is answered: it did not wait for the watch it held"
    );
}

/// A state handed over after the question read the one before and before it
/// waits for the next, the one place where a change could slip by unseen,
/// still wakes it: the question is asked again at once.
#[test]
fn a_change_between_reading_and_waiting_wakes_the_question() {
    let shared = Arc::new(Shared::holding(State::default()));
    let mut asked = 0;
    let answer = answered(
        &shared,
        move |shared, repository, state| {
            asked += 1;
            match asked {
                1 => {
                    shared.hand(2, state.clone());
                    None
                }
                _ => Some((asked, repository.agreed().0)),
            }
        },
        Duration::from_secs(10),
    );
    assert_eq!(
        answer,
        Some(Some((2, Position(2)))),
        "asked a second time, of the state handed over between reading and waiting"
    );
}

/// A state handed over from elsewhere while the question waits wakes it.
#[test]
fn a_change_while_waiting_wakes_the_question() {
    let shared = Arc::new(Shared::holding(State::default()));
    let handing = Arc::clone(&shared);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        handing.hand(2, State::default());
    });
    let answer = answered(
        &shared,
        |_, repository, _| {
            let (at, _) = repository.agreed();
            (at == Position(2)).then_some(at)
        },
        Duration::from_secs(10),
    );
    assert_eq!(answer, Some(Some(Position(2))));
}
