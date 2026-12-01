use std::collections::HashMap;
use std::hash::Hash;
use std::iter;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aya::maps::{Array, HashMap as Table, MapData, MapError};
use aya::programs::links::{FdLink, LinkOrder, PinnedLink};
use aya::programs::tc::{SchedClassifier, SchedClassifierLink, TcAttach, TcAttachType};
use aya::{Ebpf, EbpfLoader, Pod};
use tracing::{debug, info, warn};
use virtax_network_maps::{self as maps, Address, GENEVE_PORT, MOST_NAME_SERVERS, names};

use crate::entries::{self, Located};
use crate::netlink::{Change, Kind, Netlink};
use crate::outside;
use crate::system::{self, Sysctl};
use crate::{Error, HostKind, Place, Position, Routes, Settings, TapName, Transport};

pub const TUNNEL: &str = "virtax-net-tun";
pub const DEVICE: &str = "virtax-net0";

const MAPS: [&str; 12] = [
    names::NETS,
    names::TAPS,
    names::HOSTS,
    names::UNDERLAYS,
    names::SERVICES,
    names::REPLIES,
    names::PUBLIC,
    names::BACK,
    names::EGRESS,
    names::SEEN,
    names::CONFIG,
    names::TRACE,
];
pub(crate) const TAPS: &str = "taps";

#[derive(Clone, Copy, Debug)]
enum Program {
    AtTheMachine,
    FromOtherHosts,
    FromThisHost,
}

impl Program {
    const ALL: [Self; 3] = [Self::AtTheMachine, Self::FromOtherHosts, Self::FromThisHost];

    const fn name(self) -> &'static str {
        match self {
            Self::AtTheMachine => "at_the_machine",
            Self::FromOtherHosts => "from_other_hosts",
            Self::FromThisHost => "from_this_host",
        }
    }
}

pub struct Network {
    settings: Settings,
    pub(crate) ebpf: Ebpf,
    pub(crate) netlink: Netlink,
    tunnel: u32,
    device: u32,
}

impl Network {
    pub fn open(settings: Settings) -> Result<Self, Error> {
        if settings.name_servers.len() > MOST_NAME_SERVERS {
            return Err(Error::NameServers(settings.name_servers.len()));
        }
        let mut netlink = Netlink::open()?;
        system::look_at_the_host();
        let tunnel = device(&mut netlink, TUNNEL, Kind::Tunnel { port: GENEVE_PORT })?;
        system::set(Sysctl::ReversePath { device: TUNNEL })?;
        let device = device(&mut netlink, DEVICE, Kind::Dummy)?;
        netlink.add_address(device, settings.gateway)?;

        let taps = settings.pins.join(TAPS);
        std::fs::create_dir_all(&taps).map_err(|source| Error::File {
            action: "making",
            path: taps,
            source,
        })?;
        if !system::is_bpf(&settings.pins)? {
            return Err(Error::NotBpf(settings.pins));
        }
        let pins: Vec<(&str, PathBuf)> = MAPS
            .iter()
            .map(|name| (*name, settings.pins.join(name)))
            .collect();
        let mut loader = EbpfLoader::new();
        for (name, path) in &pins {
            loader.map_pin_path(name, path.as_path());
        }
        let mut ebpf = loader.load(crate::programs()).map_err(Error::Load)?;
        for program in Program::ALL {
            classifier(&mut ebpf, program)?
                .load()
                .map_err(|source| Error::Program {
                    name: program.name(),
                    source,
                })?;
        }
        let mut network = Self {
            ebpf,
            netlink,
            tunnel,
            device,
            settings,
        };
        network.configure()?;
        network.attach(
            Program::FromOtherHosts,
            tunnel,
            TcAttachType::Ingress,
            &network.settings.pins.join(Program::FromOtherHosts.name()),
        )?;
        network.attach(
            Program::FromThisHost,
            device,
            TcAttachType::Egress,
            &network.settings.pins.join(Program::FromThisHost.name()),
        )?;
        if let Some(outside) = &network.settings.outside {
            outside::keep(&outside.card)?;
        }
        info!(pins = %network.settings.pins.display(), tunnel, device, "the network is open");
        Ok(network)
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    fn configure(&mut self) -> Result<(), Error> {
        let mut name_servers = [[0; 4]; MOST_NAME_SERVERS];
        for (slot, server) in name_servers.iter_mut().zip(&self.settings.name_servers) {
            *slot = server.octets();
        }
        let config = maps::Config {
            gateway: self.settings.gateway.octets(),
            this: self.settings.this.octets(),
            tunnel: self.tunnel,
            mtu: self.settings.mtu,
            servers: u8::try_from(self.settings.name_servers.len())
                .map_err(|_| Error::NameServers(self.settings.name_servers.len()))?,
            flags: 0,
            name_servers,
        };
        let failed = |source| Error::Map {
            name: names::CONFIG,
            source,
        };
        let map = self
            .ebpf
            .map_mut(names::CONFIG)
            .ok_or(Error::NoMap(names::CONFIG))?;
        let mut array: Array<&mut MapData, maps::Config> = Array::try_from(map).map_err(failed)?;
        array.set(0, &config, 0).map_err(failed)
    }

    fn attach(
        &mut self,
        program: Program,
        index: u32,
        hook: TcAttachType,
        pin: &Path,
    ) -> Result<(), Error> {
        let classifier = classifier(&mut self.ebpf, program)?;
        let failed = |source| Error::Program {
            name: program.name(),
            source,
        };
        let replaced = if pin.exists() {
            let link = PinnedLink::from_pin(pin)
                .map_err(|source| Error::Link {
                    path: pin.to_owned(),
                    source,
                })?
                .unpin()
                .map_err(|source| Error::File {
                    action: "unpinning",
                    path: pin.to_owned(),
                    source,
                })?;
            let replaced = SchedClassifierLink::try_from(link)
                .map_err(aya::programs::ProgramError::from)
                .and_then(|link| classifier.attach_to_link(link));
            match replaced {
                Ok(id) => {
                    debug!(
                        program = program.name(),
                        index, "the pinned link now runs the loaded program"
                    );
                    Some(id)
                }
                Err(error) => {
                    warn!(program = program.name(), index, error = %error, "the pinned link could not take the program: attaching anew");
                    None
                }
            }
        } else {
            None
        };
        let id = match replaced {
            Some(id) => id,
            None => classifier
                .attach(
                    index,
                    TcAttach::Tcx {
                        attach_type: hook,
                        order: LinkOrder::default(),
                    },
                )
                .map_err(failed)?,
        };
        let link =
            FdLink::try_from(classifier.take_link(id).map_err(failed)?).map_err(|source| {
                Error::Link {
                    path: pin.to_owned(),
                    source,
                }
            })?;
        link.pin(pin).map_err(|source| Error::Pin {
            path: pin.to_owned(),
            source,
        })?;
        Ok(())
    }

    pub fn tap(&mut self, name: &TapName, address: Ipv4Addr) -> Result<u32, Error> {
        if system::index(name.as_str()).is_none() {
            system::make_tap(name)?;
        }
        let index = system::index(name.as_str()).ok_or_else(|| Error::NoTap(name.clone()))?;
        self.netlink.set(
            index,
            Change::Hardware(maps::hardware(self.settings.gateway.octets())),
        )?;
        self.netlink.set(index, Change::Mtu(self.settings.mtu))?;
        self.netlink.set(index, Change::Up)?;
        system::set(Sysctl::ReversePath {
            device: name.as_str(),
        })?;
        let pin = self.settings.pins.join(TAPS).join(name.as_str());
        self.attach(Program::AtTheMachine, index, TcAttachType::Ingress, &pin)?;
        table::<u32, maps::Tap>(&mut self.ebpf, names::TAPS)?
            .insert(
                &index,
                &maps::Tap {
                    address: address.octets(),
                },
                0,
            )
            .map_err(|source| Error::Map {
                name: names::TAPS,
                source,
            })?;
        info!(tap = %name, index, %address, "the tap carries its net");
        Ok(index)
    }

    pub fn untap(&mut self, name: &TapName) -> Result<(), Error> {
        if let Some(index) = system::index(name.as_str()) {
            let removed = table::<u32, maps::Tap>(&mut self.ebpf, names::TAPS)?.remove(&index);
            match removed {
                Ok(()) | Err(MapError::KeyNotFound) => {}
                Err(source) => {
                    return Err(Error::Map {
                        name: names::TAPS,
                        source,
                    });
                }
            }
            self.netlink.remove(index)?;
        }
        unpin(&self.settings.pins.join(TAPS).join(name.as_str()))?;
        info!(tap = %name, "the tap is gone");
        Ok(())
    }

    fn locate(place: &Place) -> Result<Located, Error> {
        match place {
            Place::Here { tap } => system::index(tap.as_str())
                .map(|tap| Located::Here { tap })
                .ok_or_else(|| Error::NoTap(tap.clone())),
            Place::On { worker } => Ok(Located::There { worker: *worker }),
        }
    }

    pub fn apply(&mut self, routes: &Routes) -> Result<(), Error> {
        let mut nets = HashMap::new();
        let mut egresses = HashMap::new();
        for net in &routes.nets {
            let address = net.address.octets();
            let located = Self::locate(&net.place)?;
            nets.insert(
                address,
                entries::net(entries::number(&net.network), located, net.at, false),
            );
            egresses.insert(address, entries::egress(net.address, &net.egress)?);
        }
        let this = maps::Host {
            underlay: self.settings.underlay.octets(),
            kind: maps::host::THIS,
            _pad: [0; 3],
        };
        let mut hosts = HashMap::from([(self.settings.this.octets(), this)]);
        for host in &routes.hosts {
            let kind = match host.kind {
                _ if host.address == self.settings.this => maps::host::THIS,
                HostKind::Worker => maps::host::WORKER,
                HostKind::Ingress => maps::host::INGRESS,
            };
            hosts.insert(
                host.address.octets(),
                maps::Host {
                    underlay: host.underlay.octets(),
                    kind,
                    _pad: [0; 3],
                },
            );
        }
        let underlays: HashMap<Address, maps::Host> =
            hosts.values().map(|host| (host.underlay, *host)).collect();
        let services: HashMap<Address, u8> = iter::once(self.settings.gateway)
            .chain(routes.services.iter().copied())
            .map(|address| (address.octets(), 1))
            .collect();
        let replies: HashMap<maps::PortKey, maps::Reply> = routes
            .replies
            .iter()
            .map(|reply| {
                let protocol = match reply.protocol {
                    Transport::Tcp => maps::protocol::TCP,
                    Transport::Udp => maps::protocol::UDP,
                };
                (
                    maps::PortKey {
                        address: reply.address.octets(),
                        port: reply.port.to_be_bytes(),
                        protocol,
                        _pad: 0,
                    },
                    maps::Reply {
                        ingress: reply.ingress.octets(),
                    },
                )
            })
            .collect();

        bring(&mut self.ebpf, names::NETS, &nets, entries::replaces)?;
        bring(&mut self.ebpf, names::EGRESS, &egresses, entries::always)?;
        bring(&mut self.ebpf, names::HOSTS, &hosts, entries::always)?;
        bring(
            &mut self.ebpf,
            names::UNDERLAYS,
            &underlays,
            entries::always,
        )?;
        bring(&mut self.ebpf, names::SERVICES, &services, entries::always)?;
        bring(&mut self.ebpf, names::REPLIES, &replies, entries::always)?;

        let routed: HashMap<Ipv4Addr, ()> = self
            .netlink
            .routes(self.device)?
            .into_iter()
            .map(|address| (address, ()))
            .collect();
        let wanted: HashMap<Ipv4Addr, ()> =
            routes.nets.iter().map(|net| (net.address, ())).collect();
        let changes = entries::changes(&routed, &wanted, entries::always);
        for (address, ()) in &changes.put {
            self.netlink
                .add_route(self.device, *address, self.settings.this)?;
        }
        for address in &changes.remove {
            self.netlink.remove_route(self.device, *address)?;
        }
        debug!(
            added = changes.put.len(),
            removed = changes.remove.len(),
            "routes to the nets"
        );

        let held: HashMap<Ipv4Addr, ()> = self
            .netlink
            .addresses(self.device)?
            .into_iter()
            .map(|address| (address, ()))
            .collect();
        let wanted: HashMap<Ipv4Addr, ()> = iter::once(self.settings.gateway)
            .chain(routes.services.iter().copied())
            .map(|address| (address, ()))
            .collect();
        let changes = entries::changes(&held, &wanted, entries::always);
        for (address, ()) in &changes.put {
            self.netlink.add_address(self.device, *address)?;
        }
        for address in &changes.remove {
            self.netlink.remove_address(self.device, *address)?;
        }
        debug!(
            added = changes.put.len(),
            removed = changes.remove.len(),
            "addresses of the host services"
        );
        if self.settings.outside.is_some() {
            outside::translate(routes.nets.iter().map(|net| net.address))?;
        }
        Ok(())
    }

    pub fn moved(&mut self, address: Ipv4Addr, place: &Place, at: Position) -> Result<(), Error> {
        let located = Self::locate(place)?;
        let failed = |source| Error::Map {
            name: names::NETS,
            source,
        };
        let mut nets = table::<Address, maps::Net>(&mut self.ebpf, names::NETS)?;
        let network = match nets.get(&address.octets(), 0) {
            Ok(net) => net.network,
            Err(MapError::KeyNotFound) => return Err(Error::NoNet(address)),
            Err(source) => return Err(failed(source)),
        };
        let entry = entries::net(network, located, at, true);
        nets.insert(&address.octets(), &entry, 0).map_err(failed)?;
        info!(%address, ?place, at = at.0, "the net moved");
        Ok(())
    }

    pub fn seen(&mut self) -> Result<Vec<(Ipv4Addr, Duration)>, Error> {
        let taps: Vec<Address> = table::<u32, maps::Tap>(&mut self.ebpf, names::TAPS)?
            .iter()
            .map(|entry| entry.map(|(_, tap)| tap.address))
            .collect::<Result<_, _>>()
            .map_err(|source| Error::Map {
                name: names::TAPS,
                source,
            })?;
        let seen = table::<Address, u64>(&mut self.ebpf, names::SEEN)?;
        let now = system::monotonic();
        let mut ago = Vec::with_capacity(taps.len());
        for address in taps {
            match seen.get(&address, 0) {
                Ok(at) => ago.push((
                    Ipv4Addr::from(address),
                    now.saturating_sub(Duration::from_nanos(at)),
                )),
                Err(MapError::KeyNotFound) => {}
                Err(source) => {
                    return Err(Error::Map {
                        name: names::SEEN,
                        source,
                    });
                }
            }
        }
        Ok(ago)
    }

    pub fn remove(mut self) -> Result<(), Error> {
        let taps = self.settings.pins.join(TAPS);
        let pinned = std::fs::read_dir(&taps).map_err(|source| Error::File {
            action: "reading",
            path: taps.clone(),
            source,
        })?;
        for entry in pinned {
            let entry = entry.map_err(|source| Error::File {
                action: "reading",
                path: taps.clone(),
                source,
            })?;
            match entry.file_name().to_str().map(str::parse::<TapName>) {
                Some(Ok(tap)) => self.untap(&tap)?,
                _ => unpin(&entry.path())?,
            }
        }
        if self.settings.outside.is_some() {
            outside::remove()?;
        }
        self.netlink.remove(self.tunnel)?;
        self.netlink.remove(self.device)?;
        for program in [Program::FromOtherHosts, Program::FromThisHost] {
            unpin(&self.settings.pins.join(program.name()))?;
        }
        for name in MAPS {
            unpin(&self.settings.pins.join(name))?;
        }
        for directory in [&taps, &self.settings.pins] {
            std::fs::remove_dir(directory).map_err(|source| Error::File {
                action: "removing",
                path: directory.clone(),
                source,
            })?;
        }
        info!(pins = %self.settings.pins.display(), "the network is removed");
        Ok(())
    }
}

fn device(netlink: &mut Netlink, name: &str, kind: Kind) -> Result<u32, Error> {
    let made = netlink.make(name, kind)?;
    let index = system::index(name).ok_or_else(|| Error::NoDevice(name.to_owned()))?;
    netlink.set(index, Change::Up)?;
    match made {
        true => info!(device = name, index, "made"),
        false => debug!(device = name, index, "kept"),
    }
    Ok(index)
}

fn classifier(ebpf: &mut Ebpf, program: Program) -> Result<&mut SchedClassifier, Error> {
    ebpf.program_mut(program.name())
        .ok_or(Error::NoProgram(program.name()))?
        .try_into()
        .map_err(|source| Error::Program {
            name: program.name(),
            source,
        })
}

pub(crate) fn table<'a, K: Pod, V: Pod>(
    ebpf: &'a mut Ebpf,
    name: &'static str,
) -> Result<Table<&'a mut MapData, K, V>, Error> {
    let map = ebpf.map_mut(name).ok_or(Error::NoMap(name))?;
    Table::try_from(map).map_err(|source| Error::Map { name, source })
}

fn bring<K, V>(
    ebpf: &mut Ebpf,
    name: &'static str,
    wanted: &HashMap<K, V>,
    replaces: impl Fn(&V, &V) -> bool,
) -> Result<(), Error>
where
    K: Pod + Eq + Hash,
    V: Pod + PartialEq,
{
    let failed = |source| Error::Map { name, source };
    let mut map = table::<K, V>(ebpf, name)?;
    let current: HashMap<K, V> = map.iter().collect::<Result<_, _>>().map_err(failed)?;
    let changes = entries::changes(&current, wanted, replaces);
    for (key, value) in &changes.put {
        map.insert(key, value, 0).map_err(failed)?;
    }
    for key in &changes.remove {
        match map.remove(key) {
            Ok(()) | Err(MapError::KeyNotFound) => {}
            Err(source) => return Err(failed(source)),
        }
    }
    debug!(
        map = name,
        put = changes.put.len(),
        removed = changes.remove.len(),
        "brought up to date"
    );
    Ok(())
}

fn unpin(path: &Path) -> Result<(), Error> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(Error::File {
            action: "removing",
            path: path.to_owned(),
            source,
        }),
    }
}
