use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

use tokio_util::sync::CancellationToken;
use virtax_cluster::NodeName;
use virtax_network::{
    Block, CardName, Edge, Egress, HostKind, HostRoute, NetRoute, NetworkId, Place, Position,
    PublicRoute, Routes, Settings, Target, Transport,
};

use crate::state::{Learned, Protocol, View, Worker};

const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 64, 0, 1);
const MTU: u16 = 1450;

#[derive(Debug, thiserror::Error)]
pub enum Unopened {
    #[error("this node's address {0} is not an IPv4 address")]
    NotV4(String),
    #[error(transparent)]
    Network(#[from] virtax_network::Error),
}

fn v4(address: IpAddr) -> Option<Ipv4Addr> {
    match address.to_canonical() {
        IpAddr::V4(address) => Some(address),
        IpAddr::V6(_) => None,
    }
}

fn at(node: &Worker) -> Option<Ipv4Addr> {
    node.at.as_str().parse().ok().and_then(v4)
}

pub fn settings(this: &str, addresses: &str, card: CardName) -> Result<Settings, Unopened> {
    let this: Ipv4Addr = this.parse().map_err(|_| Unopened::NotV4(this.to_owned()))?;
    Ok(Settings {
        addresses: addresses.parse()?,
        gateway: GATEWAY,
        this,
        mtu: MTU,
        name_servers: Vec::new(),
        underlay: this,
        pins: PathBuf::from(virtax_network::PIN_DIRECTORY),
        outside: None,
        edges: vec![Edge { card }],
    })
}

pub fn routes(view: &View, node: &NodeName) -> Routes {
    let position = Position(view.at);
    let nets = view
        .machines
        .iter()
        .filter_map(|machine| {
            let worker = at(view.worker(machine.on.as_ref()?)?)?;
            Some(machine.nets.iter().filter_map(move |net| {
                Some(NetRoute {
                    address: v4(net.address?)?,
                    network: NetworkId::new(net.network.clone()),
                    place: Place::On { worker },
                    egress: Egress::Everything,
                    at: position,
                })
            }))
        })
        .flatten()
        .collect();
    let hosts = view
        .workers
        .iter()
        .map(|worker| (worker, HostKind::Worker))
        .chain(
            view.ingresses
                .iter()
                .map(|ingress| (ingress, HostKind::Ingress)),
        )
        .filter_map(|(node, kind)| {
            let address = at(node)?;
            Some(HostRoute {
                address,
                underlay: address,
                kind,
            })
        })
        .collect();
    let held: Vec<IpAddr> = view.held_by(node).map(|(address, _)| address).collect();
    let public = view
        .ports
        .iter()
        .filter(|port| held.contains(&port.address))
        .filter_map(|port| {
            let to = port.to.as_ref()?;
            let machine = view.machine(&to.machine)?;
            let net = machine.nets.iter().find(|net| net.name == to.net)?;
            let from = port.from.as_ref().map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|block| Block::new(v4(block.network())?, block.prefix()).ok())
                    .collect()
            });
            Some(PublicRoute {
                address: v4(port.address)?,
                port: port.port,
                protocol: match port.protocol {
                    Protocol::Tcp => Transport::Tcp,
                    Protocol::Udp => Transport::Udp,
                },
                to: Target {
                    address: v4(net.address?)?,
                    port: to.port,
                },
                from,
            })
        })
        .collect();
    Routes {
        nets,
        hosts,
        services: Vec::new(),
        replies: Vec::new(),
        public,
    }
}

pub fn serve(
    settings: Settings,
    node: NodeName,
    mut learned: Learned,
    stop: CancellationToken,
) -> Result<std::thread::JoinHandle<()>, Unopened> {
    let mut network = virtax_network::Network::open(settings)?;
    let runtime = tokio::runtime::Handle::current();
    Ok(std::thread::spawn(move || {
        loop {
            let view = learned.borrow_and_update().clone();
            let routes = routes(&view, &node);
            match network.apply(&routes) {
                Ok(()) => tracing::info!(
                    public = routes.public.len(),
                    nets = routes.nets.len(),
                    hosts = routes.hosts.len(),
                    "the packet programs carry the public ports"
                ),
                Err(error) => tracing::warn!(%error, "the packet programs keep what they had"),
            }
            let next = runtime.block_on(async {
                tokio::select! {
                    () = stop.cancelled() => false,
                    changed = learned.changed() => changed.is_ok(),
                }
            });
            if !next {
                return;
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: &str = r#"
        at = 12

        [[ranges]]
        name = "ports"
        use = "ports"
        blocks = ["10.20.63.100/32", "10.20.63.102/32"]
        held = [{ address = "10.20.63.100", by = "ingress-0" }, { address = "10.20.63.102", by = "ingress-1" }]

        [[workers]]
        name = "worker-1"
        at = "10.20.63.21"

        [[ingresses]]
        name = "ingress-0"
        at = "10.20.63.11"

        [[machines]]
        id = "mch_1"
        on = "worker-1"
        phase = "running"
        nets = [{ name = "eth0", network = "net_1", address = "10.0.0.2" }]

        [[ports]]
        address = "10.20.63.100"
        port = 8080
        protocol = "tcp"
        to = { machine = "mch_1", net = "eth0", port = 80 }
        from = ["192.0.2.0/24"]

        [[ports]]
        address = "10.20.63.100"
        port = 8081
        protocol = "udp"

        [[ports]]
        address = "10.20.63.102"
        port = 8080
        protocol = "tcp"
        to = { machine = "mch_1", net = "eth0", port = 81 }
    "#;

    #[test]
    fn carries_the_public_ports_of_the_addresses_this_node_holds() {
        let view: View = toml::from_str(VIEW).unwrap();
        let routes = routes(&view, &NodeName::from("ingress-0".to_owned()));
        assert_eq!(
            routes.public,
            vec![PublicRoute {
                address: Ipv4Addr::new(10, 20, 63, 100),
                port: 8080,
                protocol: Transport::Tcp,
                to: Target {
                    address: Ipv4Addr::new(10, 0, 0, 2),
                    port: 80
                },
                from: Some(vec![Block::new(Ipv4Addr::new(192, 0, 2, 0), 24).unwrap()]),
            }]
        );
        assert_eq!(
            routes.nets,
            vec![NetRoute {
                address: Ipv4Addr::new(10, 0, 0, 2),
                network: NetworkId::new("net_1"),
                place: Place::On {
                    worker: Ipv4Addr::new(10, 20, 63, 21)
                },
                egress: Egress::Everything,
                at: Position(12),
            }]
        );
        assert_eq!(routes.hosts.len(), 2);
    }
}
