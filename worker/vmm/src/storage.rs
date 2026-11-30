use std::future::Future;
use std::path::{Path, PathBuf};

use tokio::runtime::Handle;
use tonic::Code;
use tonic::transport::Channel;
use virtax_machine::VolumeName;
use virtax_storage::storage_client::StorageClient;
use virtax_storage::{AttachRequest, DetachRequest};

#[derive(Clone)]
pub struct Storage {
    client: StorageClient<Channel>,
    vhost: PathBuf,
    runtime: Handle,
}

#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("the storage server has no volume {0}")]
    NoSuchVolume(VolumeName),
    #[error("the storage server cannot attach the volume {volume}: {status}")]
    Unreachable {
        volume: VolumeName,
        status: tonic::Status,
    },
}

pub struct Lease {
    storage: Storage,
    volume: VolumeName,
    socket: PathBuf,
}

impl Lease {
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn volume(&self) -> &VolumeName {
        &self.volume
    }
}

fn wait<F>(runtime: &Handle, future: F) -> F::Output
where
    F: Future + Send,
    F::Output: Send,
{
    std::thread::scope(|scope| {
        scope
            .spawn(|| runtime.block_on(future))
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

impl Storage {
    pub fn new(blocks: &Path, runtime: Handle) -> Self {
        let vhost = blocks.parent().map_or_else(
            || PathBuf::from("vhost"),
            |directory| directory.join("vhost"),
        );
        let client = {
            let _entered = runtime.enter();
            StorageClient::new(virtax_program::unix_channel(blocks))
        };
        Self {
            client,
            vhost,
            runtime,
        }
    }

    pub fn attach(&self, volume: &VolumeName) -> Result<Lease, Refused> {
        let mut client = self.client.clone();
        let request = AttachRequest {
            volume: volume.to_string(),
        };
        match wait(&self.runtime, client.attach(request)) {
            Ok(_) => {
                tracing::debug!(%volume, "attached");
                Ok(Lease {
                    storage: self.clone(),
                    volume: volume.clone(),
                    socket: self.vhost.join(format!("{volume}.sock")),
                })
            }
            Err(status) if status.code() == Code::NotFound => {
                Err(Refused::NoSuchVolume(volume.clone()))
            }
            Err(status) => Err(Refused::Unreachable {
                volume: volume.clone(),
                status,
            }),
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut client = self.storage.client.clone();
        let request = DetachRequest {
            volume: self.volume.to_string(),
        };
        match wait(&self.storage.runtime, client.detach(request)) {
            Ok(_) => tracing::debug!(volume = %self.volume, "detached"),
            Err(status) => {
                tracing::warn!(volume = %self.volume, %status, "cannot detach");
            }
        }
    }
}
