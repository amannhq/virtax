use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::transport::Channel;
use virtax_vmm::vmm_client::VmmClient;
use virtax_vmm::{Characters, ConsoleRequest};

const STARTING: Duration = Duration::from_secs(20);

pub struct Vmm {
    child: Child,
    pub orders: VmmClient<Channel>,
    pub console: Console,
}

impl Vmm {
    pub async fn spawn(
        program: &Path,
        socket: &Path,
        storage: &Path,
        log: &Path,
        console_log: &Path,
    ) -> anyhow::Result<Self> {
        let _ = std::fs::remove_file(socket);
        let output = std::fs::File::create(log)?;
        let child = Command::new(program)
            .arg("--orders")
            .arg(socket)
            .arg("--storage")
            .arg(storage)
            .env(
                "VIRTAX_LOG",
                std::env::var("VIRTAX_LOG").unwrap_or_else(|_| "info".into()),
            )
            .stdin(Stdio::null())
            .stdout(output.try_clone()?)
            .stderr(output)
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("{} does not start", program.display()))?;
        let started = Instant::now();
        while !socket.exists() {
            if started.elapsed() > STARTING {
                bail!("the vmm never listened on {}", socket.display());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let mut orders = VmmClient::new(virtax_program::unix_channel(socket));
        let console = Console::open(&mut orders, console_log).await?;
        Ok(Self {
            child,
            orders,
            console,
        })
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    pub async fn end(mut self) -> anyhow::Result<()> {
        self.console.reading.abort();
        if let Some(pid) = self.child.id() {
            nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(i32::try_from(pid)?),
                nix::sys::signal::Signal::SIGTERM,
            )?;
        }
        match tokio::time::timeout(Duration::from_secs(10), self.child.wait()).await {
            Ok(status) => {
                tracing::info!(status = ?status?, "the vmm ended");
            }
            Err(_) => {
                self.child.kill().await?;
            }
        }
        Ok(())
    }
}

pub struct Console {
    seen: Arc<Mutex<String>>,
    cursor: usize,
    typing: mpsc::Sender<ConsoleRequest>,
    reading: tokio::task::JoinHandle<()>,
    marks: u64,
}

impl Console {
    async fn open(orders: &mut VmmClient<Channel>, log: &Path) -> anyhow::Result<Self> {
        let (typing, typed) = mpsc::channel(16);
        let mut written = orders
            .console(ReceiverStream::new(typed))
            .await
            .context("the vmm does not open its console")?
            .into_inner();
        let seen = Arc::new(Mutex::new(String::new()));
        let filling = seen.clone();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)?;
        let reading = tokio::spawn(async move {
            while let Ok(Some(characters)) = written.message().await {
                let _ = file.write_all(&characters.bytes);
                filling
                    .lock()
                    .expect("the console is not poisoned")
                    .push_str(&String::from_utf8_lossy(&characters.bytes));
            }
        });
        Ok(Self {
            seen,
            cursor: 0,
            typing,
            reading,
            marks: 0,
        })
    }

    pub async fn wait(&mut self, wanted: &str, patience: Duration) -> anyhow::Result<String> {
        let started = Instant::now();
        loop {
            if let Some(line) = self.find(wanted) {
                return Ok(line);
            }
            if started.elapsed() > patience {
                bail!("the machine never wrote {wanted:?} in {patience:?}");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn find(&mut self, wanted: &str) -> Option<String> {
        let seen = self.seen.lock().expect("the console is not poisoned");
        let at = self.cursor + seen[self.cursor..].find(wanted)?;
        let end = at + seen[at..].find('\n')?;
        let start = seen[..at].rfind('\n').map_or(0, |newline| newline + 1);
        let line = seen[start.max(self.cursor)..end].trim_end().to_owned();
        self.cursor = end;
        Some(line)
    }

    pub async fn run(&mut self, command: &str, patience: Duration) -> anyhow::Result<Vec<String>> {
        self.marks += 1;
        let mark = format!("virtax-stand-in-done-{}", self.marks);
        let begin = self.seen.lock().expect("the console is not poisoned").len();
        self.typing
            .send(ConsoleRequest {
                typed: Some(Characters {
                    bytes: format!("{command}; echo {mark}-$((40+2))\n").into_bytes(),
                }),
            })
            .await
            .context("the console does not take what is typed")?;
        self.wait(&format!("{mark}-42"), patience).await?;
        let seen = self.seen.lock().expect("the console is not poisoned");
        let output = seen[begin.min(self.cursor)..self.cursor].to_owned();
        let lines: Vec<&str> = output
            .lines()
            .map(|line| line.trim_end_matches('\r'))
            .collect();
        let mut echoed = String::new();
        let typed = lines
            .iter()
            .position(|line| {
                echoed.push_str(line);
                echoed.contains("$((40+2))")
            })
            .map_or(0, |at| at + 1);
        Ok(lines[typed..]
            .iter()
            .filter(|line| !line.contains(&mark))
            .map(|line| (*line).to_owned())
            .collect())
    }
}

pub struct Tap {
    pub bridge: String,
    pub tap: String,
}

fn ip(arguments: &[&str]) -> anyhow::Result<()> {
    let status = std::process::Command::new("ip")
        .args(arguments)
        .status()
        .context("ip does not run")?;
    match status.success() {
        true => Ok(()),
        false => bail!("ip {} failed: {status}", arguments.join(" ")),
    }
}

impl Tap {
    pub fn make(prefix: &str, index: u32) -> anyhow::Result<Self> {
        let made = Self {
            bridge: format!("{prefix}br{index}"),
            tap: format!("{prefix}tap{index}"),
        };
        if made.tap.len() > 15 {
            bail!("{} is longer than a device name may be", made.tap);
        }
        ip(&["link", "add", &made.bridge, "type", "bridge"])?;
        ip(&["link", "set", &made.bridge, "up"])?;
        ip(&[
            "tuntap",
            "add",
            "dev",
            &made.tap,
            "mode",
            "tap",
            "multi_queue",
            "vnet_hdr",
        ])?;
        ip(&["link", "set", &made.tap, "master", &made.bridge])?;
        ip(&["link", "set", &made.tap, "up"])?;
        Ok(made)
    }

    pub fn remove(&self) {
        for device in [&self.tap, &self.bridge] {
            if let Err(error) = ip(&["link", "del", device]) {
                tracing::warn!("{error:#}");
            }
        }
    }
}

pub fn socket(work: &Path, name: &str) -> PathBuf {
    work.join(format!("vmm-{name}.sock"))
}
