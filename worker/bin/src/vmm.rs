use std::future::Future;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use tonic::transport::Channel;
use virtax_vmm::vmm_client::VmmClient;

const STARTING: Duration = Duration::from_secs(20);
/// How long a vmm is given to exit once it is told to, before it is killed.
pub const ENDING: Duration = Duration::from_secs(10);
/// How long a vmm whose machine is stopped is given to exit: it has nothing
/// left to do, and exits at once.
pub const STOPPED: Duration = Duration::from_secs(1);
const DEVICE_NAME: usize = 15;

pub type Orders = VmmClient<Channel>;

pub trait Processes: Send + Sync + 'static {
    fn spawn(&self, socket: &Path) -> anyhow::Result<()>;

    /// Ends the vmm listening on `socket`, which is killed when it has not
    /// exited `within` that time.
    fn end(
        &self,
        socket: &Path,
        within: Duration,
    ) -> impl Future<Output = anyhow::Result<()>> + Send;

    fn make_tap(&self, tap: &str) -> anyhow::Result<()>;

    fn remove_tap(&self, tap: &str);
}

pub struct Program {
    pub program: PathBuf,
    pub blocks: PathBuf,
    pub assets: Option<PathBuf>,
}

impl Processes for Program {
    fn spawn(&self, socket: &Path) -> anyhow::Result<()> {
        let log = std::fs::File::create(socket.with_extension("log"))?;
        let mut command = tokio::process::Command::new(&self.program);
        command
            .arg("--orders")
            .arg(socket)
            .arg("--storage")
            .arg(&self.blocks)
            .args(
                self.assets
                    .iter()
                    .flat_map(|assets| [std::ffi::OsStr::new("--assets"), assets.as_os_str()]),
            )
            .env(
                "VIRTAX_LOG",
                std::env::var("VIRTAX_LOG").unwrap_or_else(|_| "info".into()),
            )
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        // SAFETY: setsid is async-signal-safe and touches nothing of the parent's memory.
        unsafe {
            command.as_std_mut().pre_exec(|| {
                nix::unistd::setsid()?;
                Ok(())
            });
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("{} does not start", self.program.display()))?;
        tokio::spawn(async move {
            let ended = child.wait().await;
            tracing::info!(?ended, "a vmm ended");
        });
        Ok(())
    }

    async fn end(&self, socket: &Path, within: Duration) -> anyhow::Result<()> {
        end(socket, within).await
    }

    fn make_tap(&self, tap: &str) -> anyhow::Result<()> {
        make_tap(tap)
    }

    fn remove_tap(&self, tap: &str) {
        remove_tap(tap);
    }
}

pub async fn connect(socket: &Path) -> anyhow::Result<Orders> {
    let started = Instant::now();
    while !socket.exists() {
        if started.elapsed() > STARTING {
            bail!("the vmm never listened on {}", socket.display());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(VmmClient::new(virtax_program::unix_channel(socket)))
}

fn peer(socket: &Path) -> anyhow::Result<nix::unistd::Pid> {
    let stream = std::os::unix::net::UnixStream::connect(socket)
        .with_context(|| format!("nothing listens on {}", socket.display()))?;
    let credentials =
        nix::sys::socket::getsockopt(&stream, nix::sys::socket::sockopt::PeerCredentials)?;
    Ok(nix::unistd::Pid::from_raw(credentials.pid()))
}

async fn end(socket: &Path, within: Duration) -> anyhow::Result<()> {
    let pid = match peer(socket) {
        Ok(pid) => pid,
        Err(error) => {
            tracing::warn!("{error:#}");
            let _ = std::fs::remove_file(socket);
            return Ok(());
        }
    };
    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM)?;
    let started = Instant::now();
    while nix::sys::signal::kill(pid, None).is_ok() && started.elapsed() < within {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if nix::sys::signal::kill(pid, None).is_ok() {
        nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL)?;
    }
    let _ = std::fs::remove_file(socket);
    tracing::info!(%pid, socket = %socket.display(), "a vmm is ended");
    Ok(())
}

fn ip(arguments: &[&str]) -> anyhow::Result<()> {
    let status = std::process::Command::new("ip")
        .args(arguments)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("ip does not run")?;
    match status.success() {
        true => Ok(()),
        false => bail!("ip {} failed: {status}", arguments.join(" ")),
    }
}

pub fn tap_name(prefix: &str, machine: &str, net: &str) -> String {
    let hash = format!("{machine}/{net}")
        .bytes()
        .fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
    let mut name = format!("{prefix}{hash:08x}");
    name.truncate(DEVICE_NAME);
    name
}

fn make_tap(name: &str) -> anyhow::Result<()> {
    let _ = ip(&["link", "del", name]);
    ip(&[
        "tuntap",
        "add",
        "dev",
        name,
        "mode",
        "tap",
        "multi_queue",
        "vnet_hdr",
    ])?;
    ip(&["link", "set", name, "up"])
}

fn remove_tap(name: &str) {
    if let Err(error) = ip(&["link", "del", name]) {
        tracing::debug!("{error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_is_named_the_same_for_the_same_net_of_the_same_machine() {
        let one = tap_name("vx", "m1", "eth0");
        assert_eq!(one, tap_name("vx", "m1", "eth0"));
        assert_ne!(one, tap_name("vx", "m2", "eth0"));
        assert_eq!(one.len(), 10);
        assert_eq!(tap_name("virtax-x", "m1", "eth0").len(), 15);
    }
}
