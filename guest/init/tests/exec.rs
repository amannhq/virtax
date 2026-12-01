mod common;

use common::{assets, start};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::Code;
use tonic::transport::Channel;
use virtax_init_proto::init::init_client::InitClient;
use virtax_init_proto::init::{
    Chunk, ExecRequest, LogsRequest, NoSuchUser, Resize, Signal, Terminal, Typed, Written, exited,
    typed, written,
};

#[derive(Debug, Default, PartialEq)]
struct Seen {
    output: String,
    errors: String,
    exited: Option<exited::Exited>,
}

fn me() -> String {
    nix::unistd::getuid().to_string()
}

fn exec(command: &[&str]) -> ExecRequest {
    ExecRequest {
        command: command.iter().map(|word| (*word).to_owned()).collect(),
        user: Some(me()),
        ..ExecRequest::default()
    }
}

fn typed(typed: typed::Typed) -> ExecRequest {
    ExecRequest {
        typed: Some(Typed { typed: Some(typed) }),
        ..ExecRequest::default()
    }
}

async fn run(
    channel: Channel,
    first: ExecRequest,
    then: Vec<ExecRequest>,
) -> Result<Seen, tonic::Status> {
    let (send, receive) = mpsc::channel(16);
    send.send(first).await.expect("the exec takes its request");
    for request in then {
        send.send(request)
            .await
            .expect("the exec takes what is typed");
    }
    let mut answers = InitClient::new(channel)
        .exec(ReceiverStream::new(receive))
        .await?
        .into_inner();
    let mut seen = Seen::default();
    while let Some(Written {
        written: Some(said),
    }) = answers.message().await?
    {
        match said {
            written::Written::Output(bytes) => seen.output += &String::from_utf8_lossy(&bytes),
            written::Written::Errors(bytes) => seen.errors += &String::from_utf8_lossy(&bytes),
            written::Written::Exited(exited) => seen.exited = exited.exited,
        }
    }
    drop(send);
    Ok(seen)
}

#[tokio::test]
async fn a_command_writes_its_output_and_errors_and_says_how_it_ended() {
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let seen = run(
        channel,
        exec(&["sh", "-c", "echo out; echo err >&2; exit 3"]),
        vec![],
    )
    .await
    .unwrap();
    assert_eq!(
        seen,
        Seen {
            output: "out\n".into(),
            errors: "err\n".into(),
            exited: Some(exited::Exited::Code(3)),
        }
    );
    assert!(running.stop().await.success());
}

#[tokio::test]
async fn what_is_typed_is_the_commands_input_until_the_end() {
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let seen = run(
        channel,
        exec(&["cat"]),
        vec![
            typed(typed::Typed::Chunk(Chunk {
                bytes: b"typed in\n".to_vec(),
            })),
            typed(typed::Typed::End(true)),
        ],
    )
    .await
    .unwrap();
    assert_eq!(seen.output, "typed in\n");
    assert_eq!(seen.exited, Some(exited::Exited::Code(0)));
    assert!(running.stop().await.success());
}

#[tokio::test]
async fn the_machines_and_the_execs_variables_reach_the_command() {
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let mut request = exec(&["sh", "-c", "echo $GREETING; pwd"]);
    request.env = [("GREETING".to_owned(), "hello".to_owned())].into();
    request.cwd = Some("/tmp".to_owned());
    let seen = run(channel, request, vec![]).await.unwrap();
    assert_eq!(seen.output, "hello\n/tmp\n");
    assert!(running.stop().await.success());
}

#[tokio::test]
async fn a_terminal_carries_output_and_errors_together_and_takes_a_size() {
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let mut request = exec(&["sh", "-c", "sleep 0.3; stty size; echo err >&2"]);
    request.terminal = Some(Terminal {
        columns: 80,
        rows: 24,
    });
    let seen = run(
        channel,
        request,
        vec![typed(typed::Typed::Resize(Resize {
            columns: 100,
            rows: 30,
        }))],
    )
    .await
    .unwrap();
    assert_eq!(seen.output.replace('\r', ""), "30 100\nerr\n");
    assert_eq!(seen.errors, "");
    assert_eq!(seen.exited, Some(exited::Exited::Code(0)));
    assert!(running.stop().await.success());
}

#[tokio::test]
async fn a_signal_reaches_the_command() {
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let seen = run(
        channel,
        exec(&["sleep", "30"]),
        vec![typed(typed::Typed::Signal(Signal::Term.into()))],
    )
    .await
    .unwrap();
    assert_eq!(seen.exited, Some(exited::Exited::Signal("term".into())));
    assert!(running.stop().await.success());
}

#[tokio::test]
async fn a_command_that_outlives_its_timeout_is_killed() {
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let mut request = exec(&["sleep", "30"]);
    request.timeout = Some(0.3);
    let seen = run(channel, request, vec![]).await.unwrap();
    assert_eq!(seen.exited, Some(exited::Exited::Signal("kill".into())));
    assert!(running.stop().await.success());
}

#[tokio::test]
async fn a_command_that_cannot_start_ends_with_127() {
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let seen = run(channel, exec(&["/no/such/program"]), vec![])
        .await
        .unwrap();
    assert!(seen.errors.starts_with("cannot run /no/such/program"));
    assert_eq!(seen.exited, Some(exited::Exited::Code(127)));
    assert!(running.stop().await.success());
}

#[tokio::test]
async fn an_unknown_user_is_no_such_user() {
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let mut request = exec(&["true"]);
    request.user = Some("no-such-user-anywhere".to_owned());
    let status = run(channel, request, vec![]).await.unwrap_err();
    assert_eq!(status.code(), Code::InvalidArgument);
    let detail: NoSuchUser =
        virtax_program::failure_detail(&status, "virtax.init.NoSuchUser").unwrap();
    assert_eq!(detail.user, "no-such-user-anywhere");
    assert!(running.stop().await.success());
}

#[tokio::test]
async fn a_machine_whose_command_never_ran_has_no_logs() {
    let assets = assets();
    let (running, channel) = start(&assets).await;
    let mut lines = InitClient::new(channel)
        .logs(LogsRequest {
            follow: Some(false),
            tail: None,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(lines.message().await.unwrap(), None);
    assert!(running.stop().await.success());
}
