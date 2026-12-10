use std::net::Ipv4Addr;

use virtax_cluster::proto as cluster;
use virtax_machine::proto as model;
use virtax_network::{
    Action, Block, Egress, HostKind, HostRoute, NetRoute, NetworkId, Place, Ports, Position,
    Protocol, ReplyRoute, Routes, Rule, Transport,
};

use crate::names::NodeName;

pub const MTU: u16 = virtax_network::MTU;

pub fn gateway(addresses: Block) -> Ipv4Addr {
    Ipv4Addr::from_bits(
        (addresses.address() & addresses.mask())
            .to_bits()
            .wrapping_add(1),
    )
}

pub fn name_servers(given: &[String]) -> Vec<Ipv4Addr> {
    given
        .iter()
        .filter_map(|server| server.parse().ok())
        .take(4)
        .collect()
}

fn address(text: &str) -> Option<Ipv4Addr> {
    text.parse().ok()
}

fn block(text: &str) -> Option<Block> {
    let (address, prefix) = match text.split_once('/') {
        Some((address, prefix)) => (address, prefix.parse().ok()?),
        None => (text, 32),
    };
    Block::new(address.parse().ok()?, prefix).ok()
}

fn ports(ports: &model::PortOrRange) -> Option<Ports> {
    match ports.port_or_range.as_ref()? {
        model::port_or_range::PortOrRange::Port(port) => {
            Ports::one(u16::try_from(*port).ok()?).ok()
        }
        model::port_or_range::PortOrRange::Ports(range) => Ports::new(
            u16::try_from(range.from).ok()?,
            u16::try_from(range.to).ok()?,
        )
        .ok(),
    }
}

fn rule(rule: &model::Rule) -> Option<Rule> {
    Some(Rule {
        action: match rule.action() {
            model::rule::Action::Allow => Action::Allow,
            model::rule::Action::Deny => Action::Deny,
        },
        to: block(&rule.to)?,
        protocol: rule.protocol.map(|_| match rule.protocol() {
            model::rule::Protocol::Tcp => Protocol::Tcp,
            model::rule::Protocol::Udp => Protocol::Udp,
            model::rule::Protocol::Icmp => Protocol::Icmp,
        }),
        ports: rule.ports.iter().filter_map(ports).collect(),
    })
}

fn egress(egress: Option<&model::Egress>) -> Egress {
    match egress.and_then(|egress| egress.egress.as_ref()) {
        None | Some(model::egress::Egress::Everything(true)) => Egress::Everything,
        Some(model::egress::Egress::Everything(false)) => Egress::Nothing,
        Some(model::egress::Egress::Rules(rules)) => {
            Egress::Rules(rules.rules.iter().filter_map(rule).collect())
        }
    }
}

fn members(state: &cluster::State) -> impl Iterator<Item = (&str, Ipv4Addr, HostKind)> {
    state
        .members
        .iter()
        .filter_map(|member| match member.node.as_ref()?.kind.as_ref()? {
            cluster::learner::Kind::Worker(worker) => {
                Some((worker.name.as_str(), address(&worker.at)?, HostKind::Worker))
            }
            cluster::learner::Kind::Ingress(ingress) => Some((
                ingress.name.as_str(),
                address(&ingress.at)?,
                HostKind::Ingress,
            )),
        })
}

pub fn routes(
    state: &cluster::State,
    at: u64,
    this: &NodeName,
    tap: &dyn Fn(&str, &str) -> String,
) -> Routes {
    let workers: Vec<(&str, Ipv4Addr, HostKind)> = members(state).collect();
    let nets = state
        .machines
        .iter()
        .filter_map(|machine| Some((machine, machine.on.as_deref()?)))
        .flat_map(|(machine, on)| {
            let devices = machine
                .shape
                .as_ref()
                .map(|shape| shape.devices.as_slice())
                .unwrap_or_default();
            let place = match on == this.0.as_str() {
                true => None,
                false => workers
                    .iter()
                    .find(|(name, _, _)| *name == on)
                    .map(|(_, underlay, _)| Place::On { worker: *underlay }),
            };
            devices.iter().filter_map(move |device| {
                let Some(model::device::Kind::Net(net)) = &device.kind else {
                    return None;
                };
                let place = match &place {
                    Some(place) => place.clone(),
                    None => Place::Here {
                        tap: tap(&machine.id, &net.name).parse().ok()?,
                    },
                };
                Some(NetRoute {
                    owner: machine.id.clone(),
                    name: net.name.clone(),
                    address: address(net.address.as_deref()?)?,
                    network: NetworkId::new(net.network.as_str()),
                    place,
                    egress: egress(net.egress.as_ref()),
                    at: Position(at),
                })
            })
        })
        .collect();
    Routes {
        nets,
        hosts: workers
            .iter()
            .filter(|(name, _, _)| *name != this.0.as_str())
            .map(|(_, underlay, kind)| HostRoute {
                address: *underlay,
                underlay: *underlay,
                kind: *kind,
            })
            .collect(),
        services: Vec::new(),
        replies: replies(state, &workers),
        public: Vec::new(),
    }
}

fn net_address(state: &cluster::State, machine: &str, net: &str) -> Option<Ipv4Addr> {
    state
        .machines
        .iter()
        .find(|placed| placed.id == machine)?
        .shape
        .as_ref()?
        .devices
        .iter()
        .find_map(|device| match &device.kind {
            Some(model::device::Kind::Net(found)) if found.name == net => {
                address(found.address.as_deref()?)
            }
            _ => None,
        })
}

fn replies(state: &cluster::State, hosts: &[(&str, Ipv4Addr, HostKind)]) -> Vec<ReplyRoute> {
    state
        .ports
        .iter()
        .filter_map(|public| {
            let to = public.to.as_ref()?;
            let holder = state
                .ranges
                .iter()
                .flat_map(|range| &range.held)
                .find(|held| held.address == public.address)?;
            let ingress = hosts
                .iter()
                .find(|(name, _, _)| *name == holder.by)
                .map(|(_, underlay, _)| *underlay)?;
            Some(ReplyRoute {
                address: net_address(state, &to.machine, &to.net)?,
                protocol: match public.protocol() {
                    cluster::Protocol::Tcp => Transport::Tcp,
                    cluster::Protocol::Udp => Transport::Udp,
                },
                port: u16::try_from(to.port).ok()?,
                ingress,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(name: &str, at: &str) -> cluster::Member {
        cluster::Member {
            node: Some(cluster::Learner {
                kind: Some(cluster::learner::Kind::Worker(cluster::Worker {
                    name: name.into(),
                    at: at.into(),
                })),
            }),
            ..Default::default()
        }
    }

    fn machine(id: &str, on: &str, address: &str) -> cluster::Placed {
        cluster::Placed {
            id: id.into(),
            on: Some(on.into()),
            shape: Some(model::Shape {
                devices: vec![model::Device {
                    kind: Some(model::device::Kind::Net(model::NetDevice {
                        name: "eth0".into(),
                        network: "net_a".into(),
                        address: Some(address.into()),
                        egress: Some(model::Egress {
                            egress: Some(model::egress::Egress::Everything(false)),
                        }),
                        names: Vec::new(),
                    })),
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn a_net_here_goes_to_its_tap_and_one_elsewhere_to_its_worker() {
        let state = cluster::State {
            members: vec![
                worker("worker-0", "10.1.0.1"),
                worker("worker-1", "10.1.0.2"),
            ],
            machines: vec![
                machine("mch_a", "worker-0", "10.64.0.2"),
                machine("mch_b", "worker-1", "10.64.0.3"),
            ],
            ..Default::default()
        };
        let routes = routes(&state, 7, &"worker-0".into(), &|machine, net| {
            format!("t-{machine}-{net}")
        });
        assert_eq!(routes.nets.len(), 2);
        assert_eq!(
            routes.nets[0].place,
            Place::Here {
                tap: "t-mch_a-eth0".parse().unwrap()
            }
        );
        assert_eq!(
            routes.nets[1].place,
            Place::On {
                worker: Ipv4Addr::new(10, 1, 0, 2)
            }
        );
        assert_eq!(routes.nets[0].egress, Egress::Nothing);
        assert_eq!(
            (routes.nets[0].owner.as_str(), routes.nets[0].name.as_str()),
            ("mch_a", "eth0")
        );
        assert_eq!(routes.nets[1].at, Position(7));
        assert_eq!(routes.hosts.len(), 1);
        assert_eq!(routes.hosts[0].underlay, Ipv4Addr::new(10, 1, 0, 2));
    }

    #[test]
    fn what_a_public_port_points_at_answers_back_through_its_ingress_node() {
        let state = cluster::State {
            members: vec![
                worker("worker-0", "10.1.0.1"),
                cluster::Member {
                    node: Some(cluster::Learner {
                        kind: Some(cluster::learner::Kind::Ingress(cluster::Ingress {
                            name: "ingress-0".into(),
                            at: "10.1.0.9".into(),
                        })),
                    }),
                    ..Default::default()
                },
            ],
            machines: vec![machine("mch_a", "worker-0", "10.64.0.2")],
            ranges: vec![cluster::Range {
                held: vec![cluster::range::Held {
                    address: "203.0.113.7".into(),
                    by: "ingress-0".into(),
                }],
                ..Default::default()
            }],
            ports: vec![cluster::PublicPort {
                address: "203.0.113.7".into(),
                port: 443,
                protocol: cluster::Protocol::Tcp.into(),
                to: Some(cluster::Target {
                    machine: "mch_a".into(),
                    net: "eth0".into(),
                    port: 8443,
                }),
                ..Default::default()
            }],
            ..Default::default()
        };
        let routes = routes(&state, 1, &"worker-0".into(), &|_, _| "tap".into());
        assert_eq!(
            routes.replies,
            vec![ReplyRoute {
                address: Ipv4Addr::new(10, 64, 0, 2),
                protocol: Transport::Tcp,
                port: 8443,
                ingress: Ipv4Addr::new(10, 1, 0, 9),
            }]
        );
    }

    #[test]
    fn the_gateway_is_the_first_address_of_the_range_after_its_own() {
        let gateway = |range: &str| gateway(range.parse().expect("a block"));
        assert_eq!(gateway("10.64.0.0/10"), Ipv4Addr::new(10, 64, 0, 1));
        assert_eq!(gateway("10.70.3.9/10"), Ipv4Addr::new(10, 64, 0, 1));
        assert_eq!(gateway("172.16.8.0/22"), Ipv4Addr::new(172, 16, 8, 1));
    }

    #[test]
    fn the_worker_asks_at_most_four_name_servers_of_the_configuration_that_are_ipv4_addresses() {
        let given = [
            "9.9.9.9",
            "dns.example",
            "2620:fe::fe",
            "1.1.1.1",
            "8.8.8.8",
            "8.8.4.4",
            "4.4.4.4",
        ]
        .map(String::from);
        assert_eq!(
            name_servers(&given),
            [[9, 9, 9, 9], [1, 1, 1, 1], [8, 8, 8, 8], [8, 8, 4, 4]].map(Ipv4Addr::from)
        );
    }
}
