use std::time::Duration;

use tonic::{Response, Status};

use super::{Back, judged};
use crate::reach::proto::reach_client::ReachClient;
use crate::reach::proto::reach_server::{Reach, ReachServer};
use crate::reach::proto::{
    CallRequest, Chunk, ConsoleRequest, MoveProgress, ProgressRequest, RunsAnswer, RunsRequest,
};
use crate::reach::{Heard, RUNS_PATIENCE, ask_runs, heard};

async fn answered_after(
    wait: Duration,
    runs: Option<bool>,
) -> Result<Response<RunsAnswer>, Status> {
    tokio::time::sleep(wait).await;
    Ok(Response::new(RunsAnswer {
        runs,
        view: Some(41),
    }))
}

#[tokio::test(start_paused = true)]
async fn a_worker_slow_to_say_it_does_not_run_the_machine_is_not_taken_as_silent() {
    let said = heard(
        answered_after(Duration::from_secs(2), Some(false)),
        RUNS_PATIENCE,
    )
    .await;
    assert_eq!(said, Heard::Said(false));
    assert_eq!(judged(said, false), Back::Bring);
    assert_eq!(judged(said, true), Back::Bring);
}

#[tokio::test(start_paused = true)]
async fn a_worker_slow_to_answer_that_it_cannot_tell_is_not_settled_even_when_the_caller_says_silent()
 {
    let said = heard(answered_after(Duration::from_secs(2), None), RUNS_PATIENCE).await;
    assert_eq!(said, Heard::Unsettled { view: Some(41) });
    assert_eq!(
        judged(said, true),
        Back::NotSettled,
        "an answer is never silence"
    );
    assert_eq!(judged(said, false), Back::NotSettled);
}

#[tokio::test(start_paused = true)]
async fn only_a_worker_that_answers_nothing_is_taken_on_the_callers_word() {
    let said = heard(std::future::pending(), RUNS_PATIENCE).await;
    assert_eq!(said, Heard::Silent);
    assert_eq!(judged(said, true), Back::Bring);
    assert_eq!(judged(said, false), Back::NotHeard);
    let cut_off = heard(
        async { Err(Status::unavailable("tcp connect error")) },
        RUNS_PATIENCE,
    )
    .await;
    assert_eq!(cut_off, Heard::Silent);
    let refused = heard(
        async { Err(Status::internal("the worker's own error")) },
        RUNS_PATIENCE,
    )
    .await;
    assert_eq!(
        refused,
        Heard::Unsettled { view: None },
        "what the worker answers is an answer"
    );
    let runs = heard(answered_after(Duration::ZERO, Some(true)), RUNS_PATIENCE).await;
    assert_eq!(judged(runs, true), Back::RunsThere);
}

type Recorded = std::sync::Arc<std::sync::Mutex<Vec<RunsRequest>>>;

struct Recording(Recorded);

type Nothing<T> = std::pin::Pin<Box<dyn tokio_stream::Stream<Item = Result<T, Status>> + Send>>;

#[tonic::async_trait]
impl Reach for Recording {
    type ConsoleStream = Nothing<Chunk>;
    type CallStream = Nothing<Chunk>;
    type ProgressStream = Nothing<MoveProgress>;

    async fn console(
        &self,
        _: tonic::Request<tonic::Streaming<ConsoleRequest>>,
    ) -> Result<Response<Self::ConsoleStream>, Status> {
        Err(Status::unimplemented("console"))
    }

    async fn call(
        &self,
        _: tonic::Request<tonic::Streaming<CallRequest>>,
    ) -> Result<Response<Self::CallStream>, Status> {
        Err(Status::unimplemented("call"))
    }

    async fn progress(
        &self,
        _: tonic::Request<ProgressRequest>,
    ) -> Result<Response<Self::ProgressStream>, Status> {
        Err(Status::unimplemented("progress"))
    }

    async fn runs(
        &self,
        request: tonic::Request<RunsRequest>,
    ) -> Result<Response<RunsAnswer>, Status> {
        self.0.lock().unwrap().push(request.into_inner());
        Ok(Response::new(RunsAnswer {
            runs: Some(false),
            view: Some(7),
        }))
    }
}

#[tokio::test]
async fn every_runs_control_sends_carries_its_applied_index_with_or_without_silent() {
    let listener = tokio::net::TcpListener::bind((virtax_program::testing::loopback(), 0))
        .await
        .expect("a port");
    let address = listener.local_addr().expect("its address");
    let recorded = Recorded::default();
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(ReachServer::new(Recording(recorded.clone())))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener)),
    );
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{address}"))
        .expect("an endpoint")
        .connect_lazy();
    let mut reach = ReachClient::new(channel);
    for (at, silent) in [(1234, false), (5678, true)] {
        let said = heard(ask_runs(&mut reach, "mch_1", at, silent), RUNS_PATIENCE).await;
        assert_eq!(judged(said, silent), Back::Bring);
    }
    let received: Vec<(String, Option<u64>, bool)> = recorded
        .lock()
        .unwrap()
        .iter()
        .map(|request| (request.machine.clone(), request.at, request.keep))
        .collect();
    assert_eq!(
        received,
        [
            ("mch_1".to_owned(), Some(1234), false),
            ("mch_1".to_owned(), Some(5678), true),
        ],
        "the worker is told the asker's position on every ask, and asked to keep only for silent"
    );
}
