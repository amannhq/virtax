use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::pin::Pin;

use tokio_stream::{Stream, StreamExt};
use tonic::{Code, Request, Response, Status, Streaming};
use virtax_cluster::proto::{
    CaptureMachine, CapturedDisk, CreateMachine, HibernateMachine, IdleMachine, Member, Membership,
    MoveMachine, NewDevice, NewNet, PauseMachine, Placed, Placement, PlugDevice, RemoveMachine,
    Removed, ResumeMachine, SetEgress, SetNames, StartMachine, State, StopMachine, UnplugDevice,
    UpdateMachine, WakeMachine, Wanted, change::Change, learner, new_device,
};
use virtax_control_api::machine::machine_server::Machine as Service;
use virtax_control_api::machine::{
    CaptureRequest, Chunk, ConsoleRequest, CreateRequest, EgressRequest, GetRequest,
    HibernateRequest, IdleRequest, ListAnswer, ListRequest, MoveRequest, NamesRequest, NotBuilt,
    PauseRequest, PlugRequest, RemoveAnswer, RemoveRequest, ResizeRequest, ResumeRequest,
    StartRequest, StopRequest, UnplugRequest, UpdateRequest, WakeRequest, console_request,
};
use virtax_machine::proto::{Device, NoRoom, NoSuchMachine, Point, device, start};

use crate::api::{Api, Kind, new_id, now};
use crate::failure;
use crate::things::matches;

pub fn no_such_machine(machine: &str) -> Status {
    failure::failure(
        Code::NotFound,
        "no such machine",
        "virtax.machine.NoSuchMachine",
        &NoSuchMachine {
            machine: machine.to_owned(),
        },
    )
}

fn no_room() -> Status {
    failure::failure(
        Code::ResourceExhausted,
        "no worker has room for the machine",
        "virtax.machine.NoRoom",
        &NoRoom {},
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Need {
    pub cpus: u32,
    pub memory: u64,
}

impl Need {
    pub fn of_shape(shape: Option<&virtax_machine::proto::Shape>) -> Self {
        shape.map_or_else(Self::default, |shape| Self {
            cpus: shape.cpus,
            memory: shape.memory,
        })
    }

    fn of_start(start: Option<&virtax_machine::proto::Start>, point: Option<&Point>) -> Self {
        let size = |size: Option<&virtax_machine::proto::Size>| {
            size.map_or_else(Self::default, |size| Self {
                cpus: size.cpus,
                memory: size.memory,
            })
        };
        match start.and_then(|start| start.from.as_ref()) {
            Some(start::From::Oci(oci)) => size(oci.size.as_ref()),
            Some(start::From::Efi(efi)) => size(efi.size.as_ref()),
            Some(start::From::Point(_)) => {
                Self::of_shape(point.and_then(|point| point.shape.as_ref()))
            }
            None => Self::default(),
        }
    }
}

fn fits(state: &State, usage: Option<&virtax_cluster::Usage>, worker: &str, need: Need) -> bool {
    let Some(usage) = usage else {
        return true;
    };
    let given: u64 = state
        .machines
        .iter()
        .filter(|machine| machine.on.as_deref() == Some(worker))
        .filter(|machine| {
            matches!(
                virtax_machine::proto::Phase::try_from(machine.wanted),
                Ok(virtax_machine::proto::Phase::Running | virtax_machine::proto::Phase::Paused)
            )
        })
        .filter_map(|machine| machine.shape.as_ref())
        .map(|shape| shape.memory)
        .sum();
    let cpus = usage.cpus == 0 || need.cpus <= usage.cpus;
    let memory = usage.memory_total == 0 || given.saturating_add(need.memory) <= usage.memory_total;
    cpus && memory
}

fn worker_name(member: &Member) -> Option<&str> {
    match member.node.as_ref()?.kind.as_ref()? {
        learner::Kind::Worker(worker) => Some(&worker.name),
        learner::Kind::Ingress(_) => None,
    }
}

fn takes_machines(member: &Member) -> bool {
    member.membership() == Membership::Serving
        && member
            .placement
            .is_none_or(|placement| placement == Placement::Included as i32)
        && member.health() == virtax_cluster::proto::Health::Alive
}

fn addresses(block: &str) -> Result<(Ipv4Addr, u32), Status> {
    let unreadable = || {
        Status::failed_precondition(format!(
            "the configuration's addresses are not an IPv4 block: {block}"
        ))
    };
    let (address, prefix) = block.split_once('/').ok_or_else(unreadable)?;
    let address: Ipv4Addr = address.parse().map_err(|_| unreadable())?;
    let prefix: u32 = prefix.parse().map_err(|_| unreadable())?;
    let size = 1u32.checked_shl(32 - prefix.min(32)).unwrap_or(0);
    if !(1..=30).contains(&prefix) {
        return Err(unreadable());
    }
    let first = u32::from(address) & !(size - 1);
    Ok((Ipv4Addr::from(first + 2), size - 3))
}

fn taken_addresses(state: &State) -> BTreeSet<String> {
    state
        .machines
        .iter()
        .filter_map(|machine| machine.shape.as_ref())
        .flat_map(|shape| &shape.devices)
        .filter_map(|device| match &device.kind {
            Some(device::Kind::Net(net)) => net.address.clone(),
            _ => None,
        })
        .collect()
}

impl Api {
    pub fn place(
        &self,
        state: &State,
        point: Option<&Point>,
        need: Need,
    ) -> Result<String, Status> {
        if let Some(point) = point.filter(|point| !point.ready)
            && let Some(on) = state
                .machines
                .iter()
                .find(|machine| machine.id == point.of)
                .and_then(|machine| machine.on.clone())
        {
            return Ok(on);
        }
        let usage = self
            .cluster
            .usage()
            .lock()
            .map(|usage| usage.clone())
            .unwrap_or_default();
        state
            .members
            .iter()
            .filter(|member| takes_machines(member))
            .filter_map(worker_name)
            .filter(|name| fits(state, usage.get(*name), name, need))
            .min_by(|a, b| {
                let load = |name: &str| usage.get(name).map_or(f64::MAX, |usage| usage.load);
                load(a).total_cmp(&load(b))
            })
            .map(str::to_owned)
            .ok_or_else(no_room)
    }

    pub fn takes(&self, state: &State, worker: &str, need: Need) -> Result<(), Status> {
        let usage = self
            .cluster
            .usage()
            .lock()
            .map(|usage| usage.get(worker).copied())
            .unwrap_or_default();
        let taking = state
            .members
            .iter()
            .any(|member| worker_name(member) == Some(worker) && takes_machines(member));
        match taking && fits(state, usage.as_ref(), worker, need) {
            true => Ok(()),
            false => Err(no_room()),
        }
    }
    fn new_devices(&self, state: &State, devices: Vec<Device>) -> Result<Vec<NewDevice>, Status> {
        let mut taken = taken_addresses(state);
        let (first, count) = addresses(self.cluster.common().addresses.as_str())?;
        let mut next = (0..count).map(move |offset| Ipv4Addr::from(u32::from(first) + offset));
        devices
            .into_iter()
            .map(|device| {
                let kind = match device.kind {
                    Some(device::Kind::Block(block)) => new_device::Kind::Block(block),
                    Some(device::Kind::Net(net)) => {
                        let address = match net.address {
                            Some(address) => address,
                            None => next
                                .by_ref()
                                .map(|address| address.to_string())
                                .find(|address| !taken.contains(address))
                                .ok_or_else(|| Status::resource_exhausted("no address is free"))?,
                        };
                        taken.insert(address.clone());
                        new_device::Kind::Net(NewNet {
                            name: net.name,
                            network: net.network,
                            address,
                            egress: net.egress,
                            names: crate::limits::names(&net.names)?,
                        })
                    }
                    None => return Err(Status::invalid_argument("a device is a block or a net")),
                };
                Ok(NewDevice { kind: Some(kind) })
            })
            .collect()
    }

    fn live(&self, id: &str) -> Result<bool, Status> {
        let machine = self.machine(id)?;
        let live = |phase: i32| {
            matches!(
                virtax_machine::proto::Phase::try_from(phase),
                Ok(virtax_machine::proto::Phase::Running | virtax_machine::proto::Phase::Paused)
            )
        };
        Ok(live(machine.phase) || live(machine.wanted))
    }

    fn machine(&self, id: &str) -> Result<Placed, Status> {
        self.state()
            .machines
            .into_iter()
            .find(|machine| machine.id == id)
            .ok_or_else(|| no_such_machine(id))
    }
}

type Typed = Pin<Box<dyn Stream<Item = Result<Chunk, Status>> + Send>>;

#[tonic::async_trait]
impl Service for Api {
    async fn create(&self, request: Request<CreateRequest>) -> Result<Response<Placed>, Status> {
        let request = request.into_inner();
        let state = self.state();
        let point = match request.start.as_ref().and_then(|start| start.from.as_ref()) {
            Some(start::From::Point(from)) => {
                state.points.iter().find(|point| point.id == from.point)
            }
            _ => None,
        };
        let need = Need::of_start(request.start.as_ref(), point);
        let on = match request.on {
            Some(on) => {
                self.takes(&state, &on, need)?;
                on
            }
            None => self.place(&state, point, need)?,
        };
        crate::limits::devices(&request.devices)?;
        idle_built(request.idle.as_ref())?;
        let devices = self.new_devices(&state, request.devices)?;
        self.propose(Change::CreateMachine(CreateMachine {
            id: new_id(Kind::Machine),
            made: Some(now()),
            start: request.start,
            described: request.described,
            devices,
            on,
            idle: request.idle,
        }))
        .await
        .map(Response::new)
    }

    async fn get(&self, request: Request<GetRequest>) -> Result<Response<Placed>, Status> {
        self.machine(&request.into_inner().machine)
            .map(Response::new)
    }

    async fn list(&self, request: Request<ListRequest>) -> Result<Response<ListAnswer>, Status> {
        let request = request.into_inner();
        let machines = self
            .state()
            .machines
            .into_iter()
            .filter(|machine| request.on.as_ref().is_none_or(|on| machine.on.as_ref() == Some(on)))
            .filter(|machine| request.phase.is_none_or(|phase| machine.phase == phase))
            .filter(|machine| {
                request.kind.is_none_or(|kind| machine.shape.as_ref().is_some_and(|shape| shape.kind == kind))
            })
            .filter(|machine| {
                let devices = machine.shape.iter().flat_map(|shape| &shape.devices);
                let mut devices = devices.clone();
                request.network.as_ref().is_none_or(|network| {
                    devices.clone().any(|device| matches!(&device.kind, Some(device::Kind::Net(net)) if &net.network == network))
                }) && request.disk.as_ref().is_none_or(|disk| {
                    devices.any(|device| matches!(&device.kind, Some(device::Kind::Block(block)) if &block.disk == disk))
                })
            })
            .filter(|machine| matches(machine, request.matching.as_ref()))
            .collect();
        Ok(Response::new(ListAnswer { machines }))
    }

    async fn update(&self, request: Request<UpdateRequest>) -> Result<Response<Placed>, Status> {
        let request = request.into_inner();
        self.propose(Change::UpdateMachine(UpdateMachine {
            machine: request.machine,
            described: request.described,
        }))
        .await
        .map(Response::new)
    }

    async fn remove(
        &self,
        request: Request<RemoveRequest>,
    ) -> Result<Response<RemoveAnswer>, Status> {
        let request = request.into_inner();
        self.propose::<Removed>(Change::RemoveMachine(RemoveMachine {
            machine: request.machine,
        }))
        .await
        .map(|removed| {
            Response::new(RemoveAnswer {
                removed: removed.removed,
            })
        })
    }

    async fn start(&self, request: Request<StartRequest>) -> Result<Response<Wanted>, Status> {
        let machine = request.into_inner().machine;
        self.propose(Change::StartMachine(StartMachine { machine }))
            .await
            .map(Response::new)
    }

    async fn stop(&self, request: Request<StopRequest>) -> Result<Response<Wanted>, Status> {
        let request = request.into_inner();
        self.propose(Change::StopMachine(StopMachine {
            machine: request.machine,
            force: request.force.unwrap_or(false),
            grace: request.grace.unwrap_or(10),
        }))
        .await
        .map(Response::new)
    }

    async fn pause(&self, request: Request<PauseRequest>) -> Result<Response<Wanted>, Status> {
        let machine = request.into_inner().machine;
        self.propose(Change::PauseMachine(PauseMachine { machine }))
            .await
            .map(Response::new)
    }

    async fn resume(&self, request: Request<ResumeRequest>) -> Result<Response<Wanted>, Status> {
        let machine = request.into_inner().machine;
        self.propose(Change::ResumeMachine(ResumeMachine { machine }))
            .await
            .map(Response::new)
    }

    async fn hibernate(
        &self,
        request: Request<HibernateRequest>,
    ) -> Result<Response<Wanted>, Status> {
        let machine = request.into_inner().machine;
        self.propose(Change::HibernateMachine(HibernateMachine { machine }))
            .await
            .map(Response::new)
    }

    async fn wake(&self, request: Request<WakeRequest>) -> Result<Response<Wanted>, Status> {
        let machine = request.into_inner().machine;
        let state = self.state();
        let need = Need::of_shape(self.machine(&machine)?.shape.as_ref());
        let on = self.place(&state, None, need)?;
        self.propose(Change::WakeMachine(WakeMachine { machine, on }))
            .await
            .map(Response::new)
    }

    async fn idle(&self, request: Request<IdleRequest>) -> Result<Response<Placed>, Status> {
        let request = request.into_inner();
        idle_built(request.idle.as_ref())?;
        self.propose(Change::IdleMachine(IdleMachine {
            machine: request.machine,
            idle: request.idle,
        }))
        .await
        .map(Response::new)
    }

    async fn capture(&self, request: Request<CaptureRequest>) -> Result<Response<Point>, Status> {
        let request = request.into_inner();
        let machine = self.machine(&request.machine)?;
        let disks = machine
            .shape
            .iter()
            .flat_map(|shape| &shape.devices)
            .filter_map(|device| match &device.kind {
                Some(device::Kind::Block(block)) => Some(CapturedDisk {
                    name: block.name.clone(),
                    disk: new_id(Kind::Disk),
                    live: new_id(Kind::Layer),
                }),
                _ => None,
            })
            .collect();
        self.propose(Change::CaptureMachine(CaptureMachine {
            machine: request.machine,
            point: new_id(Kind::Point),
            made: Some(now()),
            described: request.described,
            disks,
        }))
        .await
        .map(Response::new)
    }

    async fn r#move(&self, request: Request<MoveRequest>) -> Result<Response<Placed>, Status> {
        let request = request.into_inner();
        let machine = self.machine(&request.machine)?;
        let state = self.state();
        let need = Need::of_shape(machine.shape.as_ref());
        let to = match request.to {
            Some(to) => {
                self.takes(&state, &to, need)?;
                to
            }
            None => state
                .members
                .iter()
                .filter(|member| takes_machines(member))
                .filter_map(worker_name)
                .find(|name| {
                    machine.on.as_deref() != Some(*name) && self.takes(&state, name, need).is_ok()
                })
                .map(str::to_owned)
                .ok_or_else(no_room)?,
        };
        self.propose(Change::MoveMachine(MoveMachine {
            machine: request.machine,
            to,
        }))
        .await
        .map(Response::new)
    }

    async fn resize(&self, request: Request<ResizeRequest>) -> Result<Response<Placed>, Status> {
        self.machine(&request.into_inner().machine)?;
        Err(not_built(
            "changing a running machine's processors and memory is not built yet",
        ))
    }

    async fn plug(&self, request: Request<PlugRequest>) -> Result<Response<Placed>, Status> {
        let request = request.into_inner();
        if self.live(&request.machine)? {
            return Err(not_built(
                "giving a running or paused machine a disk or a net is not built yet; stop it first",
            ));
        }
        crate::limits::devices(&request.device)?;
        let state = self.state();
        let device = self
            .new_devices(&state, request.device.into_iter().collect())?
            .pop();
        self.propose(Change::PlugDevice(PlugDevice {
            machine: request.machine,
            device,
        }))
        .await
        .map(Response::new)
    }

    async fn unplug(&self, request: Request<UnplugRequest>) -> Result<Response<Placed>, Status> {
        let request = request.into_inner();
        if self.live(&request.machine)? {
            return Err(not_built(
                "taking a disk or a net from a running or paused machine is not built yet; stop it first",
            ));
        }
        self.propose(Change::UnplugDevice(UnplugDevice {
            machine: request.machine,
            name: request.name,
        }))
        .await
        .map(Response::new)
    }

    async fn names(&self, request: Request<NamesRequest>) -> Result<Response<Placed>, Status> {
        let request = request.into_inner();
        let names = crate::limits::names(&request.names)?;
        self.propose(Change::SetNames(SetNames {
            machine: request.machine,
            net: request.net,
            names,
        }))
        .await
        .map(Response::new)
    }

    async fn egress(&self, request: Request<EgressRequest>) -> Result<Response<Placed>, Status> {
        let request = request.into_inner();
        crate::limits::rules(request.egress.as_ref())?;
        self.propose(Change::SetEgress(SetEgress {
            machine: request.machine,
            net: request.net,
            egress: request.egress,
        }))
        .await
        .map(Response::new)
    }

    async fn console(
        &self,
        request: Request<Streaming<ConsoleRequest>>,
    ) -> Result<Response<Typed>, Status> {
        let mut incoming = request.into_inner();
        let Some(console_request::Request::Machine(machine)) =
            incoming.message().await?.and_then(|first| first.request)
        else {
            return Err(Status::invalid_argument(
                "a console starts with the machine it is of",
            ));
        };
        let typed: crate::reach::Pieces = Box::pin(incoming.filter_map(|piece| match piece {
            Ok(ConsoleRequest {
                request: Some(console_request::Request::Typed(chunk)),
            }) => Some(Ok(chunk.bytes)),
            Ok(_) => None,
            Err(status) => Some(Err(status)),
        }));
        let written = self.serial(&machine, typed).await?;
        Ok(Response::new(Box::pin(
            written.map(|piece| piece.map(|bytes| Chunk { bytes })),
        )))
    }
}

pub fn not_built(what: &str) -> Status {
    crate::failure::failure(
        Code::Unavailable,
        what,
        "virtax.control.machine.NotBuilt",
        &NotBuilt {
            what: what.to_owned(),
        },
    )
}

fn idle_built(idle: Option<&virtax_machine::proto::Idle>) -> Result<(), Status> {
    let set = idle.is_some_and(|idle| {
        idle.pause_after.is_some()
            || idle.hibernate_after.is_some()
            || idle.wake_on_connection == Some(true)
    });
    match set {
        true => Err(not_built(
            "acting on a machine's idleness is not built yet: nothing would pause, hibernate or wake it",
        )),
        false => Ok(()),
    }
}
