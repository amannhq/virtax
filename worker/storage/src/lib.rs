mod blocks;
pub mod config;
pub mod engine;
mod link;
pub mod memory;
mod orders;
mod pools;
mod vhost;
mod wire;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use tonic::transport::Server;

pub use blocks::socket_name as vhost_socket_name;
pub use config::Config;

tonic::include_proto!("virtax.storage");

pub const BLOCKS: &str = "/run/virtax/storage/blocks.sock";
pub const LINK: &str = "/run/virtax/storage/link.sock";

pub struct Sockets {
    pub blocks: PathBuf,
    pub link: PathBuf,
}

pub fn vhost_socket(blocks: &Path, volume: &virtax_machine::VolumeName) -> PathBuf {
    blocks::socket(&vhost_directory(blocks), volume)
}

fn vhost_directory(blocks: &Path) -> PathBuf {
    blocks
        .parent()
        .map_or_else(|| PathBuf::from("vhost"), |parent| parent.join("vhost"))
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Engine(#[from] engine::EngineError),
    #[error(transparent)]
    Pools(#[from] pools::PoolsError),
    #[error(transparent)]
    Serve(#[from] virtax_program::Error),
}

pub async fn serve(
    config: Config,
    module: Arc<dyn memory::Module>,
    sockets: &Sockets,
    stop: CancellationToken,
) -> Result<(), Error> {
    let link = link::Link::new();
    let engine = engine::Engine::new(engine::EngineConfig {
        node: engine::NodeName::from(config.node.as_str()),
        local: config.local.clone(),
        pools: pools::open(&config.pools)?,
        chunk: config.chunk,
        segment: engine::SEGMENT,
        cluster: link.clone(),
    })?;
    let orders = orders::Orders::new(engine.clone(), link.clone(), module);
    let blocks = Arc::new(blocks::Blocks::new(
        engine.clone(),
        vhost_directory(&sockets.blocks),
        config.queues.get(),
    ));
    let ending = tokio::spawn({
        let link = link.clone();
        let stop = stop.clone();
        async move {
            stop.cancelled().await;
            link.stop();
        }
    });
    let served = tokio::try_join!(
        virtax_program::serve_unix(
            Server::builder().add_service(storage_server::StorageServer::from_arc(blocks.clone())),
            &sockets.blocks,
            stop.clone(),
        ),
        virtax_program::serve_unix(
            Server::builder().add_service(storage_link_server::StorageLinkServer::new(
                link::LinkService {
                    link: link.clone(),
                    orders,
                }
            )),
            &sockets.link,
            stop,
        ),
    );
    link.stop();
    ending.abort();
    let stopping = blocks.clone();
    let _ = tokio::task::spawn_blocking(move || {
        stopping.stop();
        engine.stop();
    })
    .await;
    served?;
    Ok(())
}
