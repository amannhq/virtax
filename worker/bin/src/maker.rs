use std::sync::Arc;

use tokio::runtime::Handle;

use crate::cluster::Cluster;
use crate::names::LayerName;
use crate::state::{AnyLayer, Change, Placed, Refused, Source};

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a maker calls them, and virtax-images makes no layer yet"
    )
)]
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

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a maker calls them, and virtax-images makes no layer yet"
    )
)]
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
