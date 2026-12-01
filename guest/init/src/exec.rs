use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nix::pty::Winsize;
use tokio::io::unix::AsyncFd;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::codegen::BoxStream;
use tonic::{Code, Status, Streaming};
use virtax_init_proto::init::{
    ExecRequest, Exited, NoSuchUser, Signal, Terminal, Typed, Written, exited, typed, written,
};

use crate::channel;
use crate::machine::{self, Machine};
use crate::spawn::{self, Ending, Stdio};
use crate::users;

const DRAIN: Duration = Duration::from_millis(20);
const END_OF_TEXT: u8 = 0x04;
const CHUNK: usize = 128 * 1024;

type Answers = mpsc::Sender<Result<Written, Status>>;

enum Io {
    Pipes {
        input: AsyncFd<OwnedFd>,
        output: AsyncFd<OwnedFd>,
        errors: AsyncFd<OwnedFd>,
    },
    Terminal(Arc<AsyncFd<OwnedFd>>),
}

fn written(written: written::Written) -> Written {
    Written {
        written: Some(written),
    }
}

fn ending(ending: Ending) -> Written {
    let exited = match ending {
        Ending::Code(code) => exited::Exited::Code(code),
        Ending::Signal(signal) => exited::Exited::Signal(spawn::signal_name(signal)),
    };
    written(written::Written::Exited(Exited {
        exited: Some(exited),
    }))
}

fn window(terminal: &Terminal) -> Winsize {
    Winsize {
        ws_row: u16::try_from(terminal.rows).unwrap_or(u16::MAX),
        ws_col: u16::try_from(terminal.columns).unwrap_or(u16::MAX),
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

fn resize(terminal: &AsyncFd<OwnedFd>, columns: u32, rows: u32) {
    let size = window(&Terminal { columns, rows });
    // SAFETY: TIOCSWINSZ reads a winsize from a local that lives across the call.
    unsafe { libc::ioctl(terminal.as_raw_fd(), libc::TIOCSWINSZ, &raw const size) };
}

fn signal(pid: i32, signal: Signal) {
    let signal = match signal {
        Signal::Int => libc::SIGINT,
        Signal::Term => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
        Signal::Hup => libc::SIGHUP,
    };
    // SAFETY: kill takes plain numbers; the group is the command's own session.
    if unsafe { libc::kill(-pid, signal) } < 0 {
        // SAFETY: as above, the command alone.
        unsafe { libc::kill(pid, signal) };
    }
}

fn no_such_user(users::NoSuchUser(user): users::NoSuchUser) -> Status {
    virtax_program::failure(
        Code::InvalidArgument,
        "the machine has no such user",
        "virtax.init.NoSuchUser",
        &NoSuchUser { user },
    )
}

pub async fn exec(
    machine: Arc<Machine>,
    mut requests: Streaming<ExecRequest>,
) -> Result<BoxStream<Written>, Status> {
    let first = requests
        .message()
        .await?
        .ok_or_else(|| Status::invalid_argument("an exec needs its request"))?;
    if first.command.is_empty() {
        return Err(Status::invalid_argument("an exec needs a command"));
    }
    let user = users::find(Path::new("/"), first.user.as_deref()).map_err(no_such_user)?;
    let terminal = first.terminal;
    let variables = crate::environment::of_an_exec(
        &machine.variables(),
        &user,
        first.env.clone(),
        Path::new("/"),
    );
    let cwd = first.cwd.as_ref().map_or_else(
        || {
            Some(user.home.clone())
                .filter(|home| home.is_dir())
                .unwrap_or_else(|| PathBuf::from("/"))
        },
        PathBuf::from,
    );
    let (stdio, io) = match &terminal {
        Some(size) => {
            let pty = nix::pty::openpty(Some(&window(size)), None)
                .map_err(|error| Status::internal(error.to_string()))?;
            nix::fcntl::fcntl(
                &pty.master,
                nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC),
            )
            .map_err(|error| Status::internal(error.to_string()))?;
            let master =
                channel::own(pty.master).map_err(|error| Status::internal(error.to_string()))?;
            (Stdio::Terminal(pty.slave), Io::Terminal(Arc::new(master)))
        }
        None => {
            let pipes = || {
                nix::unistd::pipe2(nix::fcntl::OFlag::O_CLOEXEC)
                    .map_err(|error| Status::internal(error.to_string()))
            };
            let (input_end, input) = pipes()?;
            let (output, output_end) = pipes()?;
            let (errors, errors_end) = pipes()?;
            let own =
                |fd: OwnedFd| channel::own(fd).map_err(|error| Status::internal(error.to_string()));
            (
                Stdio::Pipes {
                    input: input_end,
                    output: output_end,
                    errors: errors_end,
                },
                Io::Pipes {
                    input: own(input)?,
                    output: own(output)?,
                    errors: own(errors)?,
                },
            )
        }
    };
    let plan = machine::plan(&first.command, &variables, &cwd, user, stdio)
        .map_err(|error| Status::internal(error.to_string()))?;
    let world = machine.world();
    let joined = tokio::task::spawn_blocking(move || {
        let joined = spawn::join(&plan, world.as_ref().map(AsFd::as_fd));
        drop(plan);
        joined
    })
    .await
    .map_err(|error| Status::internal(error.to_string()))?;
    let (send, receive) = mpsc::channel(64);
    let timeout = first
        .timeout
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
    match joined {
        Ok(joined) => {
            let keep = first.keep.unwrap_or(false);
            tokio::spawn(session(
                io,
                joined,
                first.typed,
                requests,
                timeout,
                send,
                keep,
            ));
        }
        Err(error) => {
            let said = format!("cannot run {}: {error}\n", first.command.join(" ")).into_bytes();
            let said = match terminal {
                Some(_) => written::Written::Output(said),
                None => written::Written::Errors(said),
            };
            let _ = send.send(Ok(written(said))).await;
            let _ = send.send(Ok(ending(Ending::Code(127)))).await;
        }
    }
    Ok(Box::pin(ReceiverStream::new(receive)))
}

async fn type_in(
    pid: i32,
    input: Option<AsyncFd<OwnedFd>>,
    terminal: Option<Arc<AsyncFd<OwnedFd>>>,
    first: Option<Typed>,
    mut requests: Streaming<ExecRequest>,
    keep: bool,
) {
    let mut input = input;
    let mut pending = first;
    loop {
        let typed = match pending.take() {
            Some(typed) => typed,
            None => match requests.message().await {
                Ok(Some(request)) => match request.typed {
                    Some(typed) => typed,
                    None => continue,
                },
                _ => {
                    match &terminal {
                        Some(_) if keep => {}
                        Some(terminal) => {
                            let _ = channel::write_all(terminal, &[END_OF_TEXT]).await;
                        }
                        None => input = None,
                    }
                    drop(input);
                    return;
                }
            },
        };
        match typed.typed {
            Some(typed::Typed::Chunk(chunk)) => {
                let written = match (&input, &terminal) {
                    (_, Some(terminal)) => channel::write_all(terminal, &chunk.bytes).await,
                    (Some(input), None) => channel::write_all(input, &chunk.bytes).await,
                    (None, None) => Ok(()),
                };
                if let Err(error) = written {
                    tracing::debug!(%error, "the command takes no more input");
                }
            }
            Some(typed::Typed::Resize(size)) => {
                if let Some(terminal) = &terminal {
                    resize(terminal, size.columns, size.rows);
                }
            }
            Some(typed::Typed::Signal(sent)) => {
                if let Ok(sent) = Signal::try_from(sent) {
                    signal(pid, sent);
                }
            }
            Some(typed::Typed::End(_)) => match &terminal {
                Some(terminal) => {
                    let _ = channel::write_all(terminal, &[END_OF_TEXT]).await;
                }
                None => input = None,
            },
            None => {}
        }
    }
}

async fn read_some(from: &AsyncFd<OwnedFd>, buffer: &mut [u8]) -> usize {
    channel::read(from, buffer).await.unwrap_or(0)
}

async fn session(
    io: Io,
    joined: spawn::Joined,
    first: Option<Typed>,
    requests: Streaming<ExecRequest>,
    timeout: Option<Duration>,
    send: Answers,
    keep: bool,
) {
    const GONE_GRACE: Duration = Duration::from_secs(3);
    let pid = joined.pid;
    let report = match channel::own(joined.report) {
        Ok(report) => report,
        Err(error) => {
            tracing::error!(%error, "cannot follow the command");
            return;
        }
    };
    let (input, output, errors, terminal) = match io {
        Io::Pipes {
            input,
            output,
            errors,
        } => (Some(input), Arc::new(output), Some(errors), None),
        Io::Terminal(terminal) => (None, Arc::clone(&terminal), None, Some(terminal)),
    };
    let typing = tokio::spawn(type_in(pid, input, terminal, first, requests, keep));
    let deadline = async {
        match timeout {
            Some(timeout) => tokio::time::sleep(timeout).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(deadline);
    let (mut output_open, mut errors_open) = (true, errors.is_some());
    let mut output_buffer = vec![0u8; CHUNK];
    let mut errors_buffer = vec![0u8; CHUNK];
    let mut status = [0u8; 4];
    let mut killed = false;
    let mut gone: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;
    let ended = loop {
        tokio::select! {
            () = send.closed(), if gone.is_none() && !keep => {
                tracing::info!(pid, "the caller of a command run inside went away; it is asked to end");
                signal(pid, Signal::Term);
                gone = Some(Box::pin(tokio::time::sleep(GONE_GRACE)));
            }
            () = async { match gone.as_mut() { Some(grace) => grace.as_mut().await, None => std::future::pending().await } }, if gone.is_some() && !killed => {
                killed = true;
                signal(pid, Signal::Kill);
            }
            read = read_some(&output, &mut output_buffer), if output_open => match read {
                0 => output_open = false,
                read => {
                    let bytes = output_buffer.get(..read).unwrap_or_default().to_vec();
                    if send.send(Ok(written(written::Written::Output(bytes)))).await.is_err() && !keep {
                        signal(pid, Signal::Kill);
                    }
                }
            },
            read = async { match &errors { Some(errors) => read_some(errors, &mut errors_buffer).await, None => 0 } }, if errors_open => match read {
                0 => errors_open = false,
                read => {
                    let bytes = errors_buffer.get(..read).unwrap_or_default().to_vec();
                    if send.send(Ok(written(written::Written::Errors(bytes)))).await.is_err() && !keep {
                        signal(pid, Signal::Kill);
                    }
                }
            },
            read = channel::read_exact(&report, &mut status) => break match read {
                Ok(()) => Ending::of(i32::from_le_bytes(status)),
                Err(_) => Ending::Signal(libc::SIGKILL),
            },
            () = &mut deadline, if !killed => {
                killed = true;
                signal(pid, Signal::Kill);
            }
        }
    };
    let drains = [
        (Some(&*output), output_open, true),
        (errors.as_ref(), errors_open, false),
    ];
    for (from, open, is_output) in drains {
        let Some(from) = from.filter(|_| open) else {
            continue;
        };
        let mut buffer = vec![0u8; CHUNK];
        while let Ok(read) = tokio::time::timeout(DRAIN, read_some(from, &mut buffer)).await {
            if read == 0 {
                break;
            }
            let bytes = buffer.get(..read).unwrap_or_default().to_vec();
            let said = match is_output {
                true => written::Written::Output(bytes),
                false => written::Written::Errors(bytes),
            };
            if send.send(Ok(written(said))).await.is_err() {
                break;
            }
        }
    }
    typing.abort();
    let _ = send.send(Ok(ending(ended))).await;
}
