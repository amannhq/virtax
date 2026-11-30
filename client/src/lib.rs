use tonic::transport::{Channel, Endpoint};
use virtax_control_api::cluster::cluster_client::ClusterClient;
use virtax_control_api::disk::disk_client::DiskClient;
use virtax_control_api::machine::machine_client::MachineClient;
use virtax_control_api::network::network_client::NetworkClient;
use virtax_control_api::point::point_client::PointClient;

pub use virtax_control_api as api;

#[derive(Debug, thiserror::Error)]
#[error("not a name the control API can be reached at: {0}")]
pub struct Unreachable(String);

#[derive(Clone)]
pub struct Client {
    channel: Channel,
}

#[derive(Clone)]
pub struct Services {
    pub cluster: ClusterClient<Channel>,
    pub network: NetworkClient<Channel>,
    pub disk: DiskClient<Channel>,
    pub machine: MachineClient<Channel>,
    pub point: PointClient<Channel>,
}

impl Client {
    pub fn new(api: &str) -> Result<Self, Unreachable> {
        let uri = format!("http://{api}:{}", virtax_control_api::PORT);
        let channel = Endpoint::from_shared(uri.clone())
            .map_err(|_| Unreachable(uri))?
            .connect_lazy();
        Ok(Self { channel })
    }

    pub fn reach(&self) -> Services {
        Services {
            cluster: ClusterClient::new(self.channel.clone()),
            network: NetworkClient::new(self.channel.clone()),
            disk: DiskClient::new(self.channel.clone()),
            machine: MachineClient::new(self.channel.clone()),
            point: PointClient::new(self.channel.clone()),
        }
    }
}
