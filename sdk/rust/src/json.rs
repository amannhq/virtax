//! What every answer is as JSON: the spec's own shape, which vx's `--json` prints and the API's JSON gives.

use std::time::{Duration, SystemTime};

use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};

use crate::disk::{Disk, DiskState, ImageSays};
use crate::error::{Conflict, Error, Exhausted, Forbidden, Invalid, Missing, Unavailable, Unready};
use crate::machine::{
    Block, CalledOff, Device, Egress, Ended, EnvValue, Inside, Machine, Most, Net, Ports, Rule,
    SecretFile, SecretRef, Shape, UsesService, Wanted,
};
use crate::network::Network;
use crate::point::{Point, PointDisk, PointState};
use crate::units::Bytes;

struct Time(SystemTime);

impl Serialize for Time {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&prost_types::Timestamp::from(self.0))
    }
}

struct Seconds(Duration);

impl Serialize for Seconds {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.0.as_secs())
    }
}

/// Writes an object's fields; one that has no value is left out.
struct Object<M>(M);

impl<M: SerializeMap> Object<M> {
    fn field<V: Serialize + ?Sized>(&mut self, name: &str, value: &V) -> Result<(), M::Error> {
        self.0.serialize_entry(name, value)
    }

    fn maybe<V: Serialize>(&mut self, name: &str, value: Option<V>) -> Result<(), M::Error> {
        match value {
            Some(value) => self.0.serialize_entry(name, &value),
            None => Ok(()),
        }
    }

    fn end(self) -> Result<M::Ok, M::Error> {
        self.0.end()
    }
}

fn object<S: Serializer>(serializer: S) -> Result<Object<S::SerializeMap>, S::Error> {
    serializer.serialize_map(None).map(Object)
}

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.get())
    }
}

impl Serialize for Most {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("cpus", &self.cpus.unwrap_or_default())?;
        out.field("memory", &self.memory.map(Bytes::get).unwrap_or_default())?;
        out.end()
    }
}

impl Serialize for Ports {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::One(port) => serializer.serialize_u16(*port),
            Self::Span(from, to) => {
                let mut out = object(serializer)?;
                out.field("from", from)?;
                out.field("to", to)?;
                out.end()
            }
        }
    }
}

impl Serialize for Rule {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("action", &self.action)?;
        out.field("to", &self.to)?;
        out.maybe("protocol", self.protocol)?;
        out.field("ports", &self.ports)?;
        out.end()
    }
}

impl Serialize for Egress {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Everything => serializer.serialize_bool(true),
            Self::Nothing => serializer.serialize_bool(false),
            Self::Rules(rules) => {
                let mut out = serializer.serialize_seq(Some(rules.len()))?;
                for rule in rules {
                    out.serialize_element(rule)?;
                }
                out.end()
            }
        }
    }
}

impl Serialize for Block {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("kind", "block")?;
        out.field("name", &self.name)?;
        out.field("disk", &self.disk)?;
        out.maybe("mountAt", self.mount_at.as_ref())?;
        out.end()
    }
}

impl Serialize for Net {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("kind", "net")?;
        out.field("name", &self.name)?;
        out.field("network", &self.network)?;
        out.maybe("address", self.address.as_ref())?;
        out.field("egress", &self.egress)?;
        out.field("names", &self.names)?;
        out.end()
    }
}

impl Serialize for Device {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Block(block) => block.serialize(serializer),
            Self::Net(net) => net.serialize(serializer),
        }
    }
}

impl Serialize for Shape {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("cpus", &self.cpus)?;
        out.field("memory", &self.memory)?;
        out.maybe("most", self.most)?;
        out.field("kind", &self.kind)?;
        out.field("devices", &self.devices)?;
        out.end()
    }
}

impl Serialize for SecretRef {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("store", &self.store)?;
        out.field("name", &self.name)?;
        out.end()
    }
}

impl Serialize for EnvValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text(text) => serializer.serialize_str(text),
            Self::Secret(secret) => secret.serialize(serializer),
        }
    }
}

impl Serialize for SecretFile {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("path", &self.path)?;
        out.field("secret", &self.secret)?;
        out.maybe("mode", self.mode)?;
        out.maybe("user", self.user.as_ref())?;
        out.end()
    }
}

impl Serialize for UsesService {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("service", &self.service)?;
        out.maybe("config", self.config.as_ref())?;
        out.end()
    }
}

impl Serialize for Inside {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("command", &self.run.command)?;
        out.field("args", &self.run.args)?;
        out.maybe("workdir", self.run.workdir.as_ref())?;
        out.maybe("user", self.run.user.as_ref())?;
        out.maybe("whenItEnds", self.run.when_it_ends)?;
        out.maybe("stopSignal", self.run.stop_signal.as_ref())?;
        out.field("env", &self.environment.env)?;
        out.field("envFrom", &self.environment.env_from)?;
        out.field("files", &self.environment.files)?;
        out.field("services", &self.services)?;
        out.end()
    }
}

impl Serialize for Ended {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        match self {
            Self::Code(code) => out.field("code", code)?,
            Self::Signal(signal) => out.field("signal", signal)?,
        }
        out.end()
    }
}

impl Serialize for CalledOff {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("doing", &self.doing)?;
        out.field("why", &self.why)?;
        out.maybe("at", self.at.map(Time))?;
        out.end()
    }
}

impl Serialize for Machine {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("id", &self.id)?;
        out.field("name", &self.name)?;
        out.field("labels", &self.labels)?;
        out.field("tags", &self.tags)?;
        out.maybe("made", self.made.map(Time))?;
        out.field("shape", &self.shape)?;
        out.maybe("inside", self.inside.as_ref())?;
        out.maybe("ended", self.ended.as_ref())?;
        out.maybe("on", self.on.as_ref())?;
        out.field("phase", &self.phase)?;
        out.field("wanted", &self.wanted)?;
        out.maybe("from", self.from.as_ref())?;
        out.maybe("waiting", self.waiting.as_ref())?;
        out.maybe("moving", self.moving.as_ref())?;
        out.maybe("gently", self.gently.map(Seconds))?;
        out.maybe("calledOff", self.called_off.as_ref())?;
        out.end()
    }
}

impl Serialize for Wanted {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("machine", &self.machine)?;
        out.field("wanted", &self.wanted)?;
        out.maybe("gently", self.gently.map(Seconds))?;
        out.end()
    }
}

impl Serialize for ImageSays {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("image", &self.image)?;
        out.field("command", &self.command)?;
        out.field("args", &self.args)?;
        out.field("env", &self.env)?;
        out.maybe("workdir", self.workdir.as_ref())?;
        out.maybe("user", self.user.as_ref())?;
        out.maybe("stopSignal", self.stop_signal.as_ref())?;
        out.end()
    }
}

impl Serialize for Disk {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("id", &self.id)?;
        out.field("name", &self.name)?;
        out.field("labels", &self.labels)?;
        out.field("tags", &self.tags)?;
        out.maybe("made", self.made.map(Time))?;
        out.field("size", &self.size)?;
        out.field("ready", &matches!(self.state, DiskState::Ready))?;
        out.field("frozen", &self.frozen)?;
        out.maybe("says", self.says.as_ref())?;
        match &self.state {
            DiskState::Failed { why } => out.field("failed", why)?,
            DiskState::Making {
                waiting: Some(waiting),
            } => out.field("waiting", waiting)?,
            DiskState::Making { waiting: None } | DiskState::Ready => {}
        }
        out.end()
    }
}

impl Serialize for Network {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("id", &self.id)?;
        out.field("name", &self.name)?;
        out.field("labels", &self.labels)?;
        out.field("tags", &self.tags)?;
        out.maybe("made", self.made.map(Time))?;
        out.end()
    }
}

impl Serialize for PointDisk {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("name", &self.name)?;
        out.field("disk", &self.disk)?;
        out.end()
    }
}

impl Serialize for Point {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field("id", &self.id)?;
        out.field("of", &self.of)?;
        out.field("name", &self.name)?;
        out.field("labels", &self.labels)?;
        out.field("tags", &self.tags)?;
        out.maybe("made", self.made.map(Time))?;
        out.field("shape", &self.shape)?;
        out.field("disks", &self.disks)?;
        out.maybe("inside", self.inside.as_ref())?;
        out.field("ready", &matches!(self.state, PointState::Ready))?;
        if let PointState::Failed { why } = &self.state {
            out.field("failed", why)?;
        }
        out.end()
    }
}

/// A failure as JSON: its class, the API's sentence, and its fields.
impl Serialize for Error {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = object(serializer)?;
        out.field(
            "failure",
            self.class().unwrap_or(crate::Class::Unavailable).as_str(),
        )?;
        out.field("reason", &self.reason())?;
        match self {
            Self::Invalid(failure) => invalid(failure, &mut out)?,
            Self::Missing(failure) => missing(failure, &mut out)?,
            Self::Conflict(failure) => conflict(failure, &mut out)?,
            Self::Exhausted(
                Exhausted::NoRoom
                | Exhausted::NoAddressFree
                | Exhausted::PoolFull
                | Exhausted::Other { .. },
            )
            | Self::Forbidden(
                Forbidden::Unproven | Forbidden::NeedsPerson | Forbidden::Other { .. },
            )
            | Self::Unavailable(
                Unavailable::NoLeader | Unavailable::NotInApi | Unavailable::Other { .. },
            )
            | Self::Transport(_) => {}
            Self::Unavailable(Unavailable::OutcomeUnknown { why }) => out.field("why", why)?,
            Self::Unavailable(Unavailable::NotBuilt { what }) => out.field("what", what)?,
            Self::Unavailable(Unavailable::Unreachable { machine }) => {
                out.field("machine", machine)?
            }
        }
        out.end()
    }
}

fn invalid<M: SerializeMap>(failure: &Invalid, out: &mut Object<M>) -> Result<(), M::Error> {
    match failure {
        Invalid::NameTwice { name } | Invalid::NotAName { name } => out.field("name", name),
        Invalid::NothingToRun { disk } => out.field("disk", disk),
        Invalid::NotSmaller { size } => out.field("size", size),
        Invalid::NotASignal { signal } => out.field("signal", signal),
        Invalid::OverLimit { what } => out.field("what", what),
        Invalid::OverMost { most } => out.field("most", most),
        Invalid::NotAStep { below, above } => {
            out.field("below", below)?;
            out.maybe("above", *above)
        }
        Invalid::OtherRegistry {
            credential,
            registry,
            image,
        } => {
            out.field("credential", credential)?;
            out.field("registry", registry)?;
            out.field("image", image)
        }
        Invalid::NotWorker { node } => out.field("node", node),
        Invalid::Other { .. } => Ok(()),
    }
}

fn missing<M: SerializeMap>(failure: &Missing, out: &mut Object<M>) -> Result<(), M::Error> {
    match failure {
        Missing::NoSuchMachine { machine } => out.field("machine", machine),
        Missing::NoSuchDisk { disk } => out.field("disk", disk),
        Missing::NoSuchNetwork { network } => out.field("network", network),
        Missing::NoSuchPoint { point } => out.field("point", point),
        Missing::NoSuchDevice { name } => out.field("name", name),
        Missing::NoSuchStore { store } => out.field("store", store),
        Missing::NoSuchSecret { secret } => out.field("secret", secret),
        Missing::NoSuchCredential { credential } => out.field("credential", credential),
        Missing::NoSuchNode { node } => out.field("node", node),
        Missing::Other { .. } => Ok(()),
    }
}

fn conflict<M: SerializeMap>(failure: &Conflict, out: &mut Object<M>) -> Result<(), M::Error> {
    match failure {
        Conflict::WrongPhase { phase, toward } => {
            out.field("phase", phase)?;
            out.maybe("toward", *toward)
        }
        Conflict::NameInUse { name } => out.field("name", name),
        Conflict::DiskInUse { disk, machine } => {
            out.field("disk", disk)?;
            out.field("machine", machine)
        }
        Conflict::DiskFrozen { disk } => out.field("disk", disk),
        Conflict::DiskHeld { disk, point } => {
            out.field("disk", disk)?;
            out.field("point", point)
        }
        Conflict::NotReady { what } => match what {
            Unready::Disk(disk) => out.field("disk", disk),
            Unready::Point(point) => out.field("point", point),
        },
        Conflict::NeverReady { disk, why } => {
            out.field("disk", disk)?;
            out.field("why", why)
        }
        Conflict::PointFailed { point, why } => {
            out.field("point", point)?;
            out.field("why", why)
        }
        Conflict::Mismatch { device } => out.field("device", device),
        Conflict::AddressTaken { address } => out.field("address", address),
        Conflict::NetworkInUse { network } => out.field("network", network),
        Conflict::NoInit { machine } => out.field("machine", machine),
        Conflict::BootBlockStays { block } => out.field("block", block),
        Conflict::NotDrained { node } => out.field("node", node),
        Conflict::Other { .. } => Ok(()),
    }
}
