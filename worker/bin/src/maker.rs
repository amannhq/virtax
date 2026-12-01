use std::path::PathBuf;
use std::sync::Arc;

use virtax_images::{Granted, NotGranted};
use virtax_storage::engine;

use tokio::runtime::Handle;

use crate::cluster::Cluster;
use crate::names::{LayerName, NodeName};
use crate::state::{AnyLayer, Change, Placed, Refused, Source};

pub trait Hooks: Send + Sync {
    fn grant(&self, layer: &LayerName) -> Result<Placed, Refused>;

    fn whole(&self, layer: &LayerName);
}

pub struct Made {
    pub size: u64,
    pub says: Option<virtax_machine::proto::ImageSays>,
}

pub trait Maker: Send + Sync + 'static {
    fn make(
        &self,
        source: &Source,
        layer: &LayerName,
        hooks: Arc<dyn Hooks>,
    ) -> anyhow::Result<Made>;
}

pub struct ClusterHooks<C> {
    pub cluster: Arc<C>,
    pub runtime: Handle,
}

impl<C: Cluster> Hooks for ClusterHooks<C> {
    fn grant(&self, layer: &LayerName) -> Result<Placed, Refused> {
        self.runtime
            .block_on(self.cluster.grant(&AnyLayer::Disk(layer.clone())))
    }

    fn whole(&self, layer: &LayerName) {
        self.cluster
            .register(Change::Whole(AnyLayer::Disk(layer.clone())));
    }
}

const ROOM: u64 = 1 << 30;
const LEAST: u64 = 10 << 30;
const MIB: u64 = 1 << 20;

pub struct Images {
    pub node: NodeName,
    pub pools: virtax_images::Pools,
    pub scratch: PathBuf,
}

struct Bridge(Arc<dyn Hooks>);

impl virtax_images::ClusterHooks for Bridge {
    fn grant(&self, layer: &engine::LayerName) -> Result<Granted, NotGranted> {
        self.0
            .grant(&LayerName::from(layer.as_str()))
            .map(|placed| Granted {
                on: engine::PoolName::from(placed.on.0.as_str()),
                at: placed.at,
            })
            .map_err(|refused| match refused {
                Refused::PoolFull => NotGranted::PoolFull,
                other => NotGranted::Unanswered(other.to_string()),
            })
    }

    fn whole(&self, layer: &engine::LayerName) {
        self.0.whole(&LayerName::from(layer.as_str()));
    }
}

fn says(says: virtax_images::ImageSays) -> virtax_machine::proto::ImageSays {
    virtax_machine::proto::ImageSays {
        image: says.image.as_str().to_owned(),
        command: says.command,
        args: says.args,
        env: says.env.into_iter().collect(),
        workdir: says.workdir,
        user: says.user,
    }
}

impl Maker for Images {
    fn make(
        &self,
        source: &Source,
        layer: &LayerName,
        hooks: Arc<dyn Hooks>,
    ) -> anyhow::Result<Made> {
        let source = match source {
            Source::Empty { size } => virtax_images::Source::Empty { size: *size },
            Source::Image {
                image,
                size,
                credentials,
            } => virtax_images::Source::Image {
                image: virtax_images::ImageName::new(image.as_str()),
                credentials: credentials
                    .as_ref()
                    .map(|credentials| virtax_images::Credentials {
                        username: credentials.username.clone(),
                        password: credentials.password.clone(),
                    }),
                size: *size,
            },
            Source::Url { url } => virtax_images::Source::Url { url: url.clone() },
        };
        std::fs::create_dir_all(&self.scratch)?;
        let layer = engine::LayerName::from(layer.0.as_str());
        let making = virtax_images::Making {
            node: engine::NodeName::from(self.node.0.as_str()),
            pools: &self.pools,
            scratch: &self.scratch,
        };
        let made =
            match virtax_images::make(&source, &layer, &making, Arc::new(Bridge(hooks.clone()))) {
                Err(virtax_images::MakeError::Finish(virtax_images::FinishError::TooSmall {
                    size: 0,
                    needs,
                })) => {
                    let source = match source {
                        virtax_images::Source::Image {
                            image,
                            credentials,
                            size: _,
                        } => virtax_images::Source::Image {
                            image,
                            credentials,
                            size: (needs + ROOM).max(LEAST).next_multiple_of(MIB),
                        },
                        other => other,
                    };
                    virtax_images::make(&source, &layer, &making, Arc::new(Bridge(hooks)))?
                }
                made => made?,
            };
        Ok(Made {
            size: made.size,
            says: made.says.map(says),
        })
    }
}
