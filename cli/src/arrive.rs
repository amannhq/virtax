use serde_json::json;
use virtax_client::api::cluster::{self as cluster_api, event::What, machine_called_off};
use virtax_client::api::machine as api;
use virtax_cluster::proto::Placed;
use virtax_machine::proto::Phase;

use crate::cx::Control;
use crate::failure::{Class, Failure};
use crate::json::Json;
use crate::machine::phase_word;
use crate::out::{Out, Status, View};

/// What a wait ends at: a phase, or a move that has landed.
#[derive(Clone, Copy)]
pub enum Until {
    Phase(Phase),
    Moved,
}

/// The machine's own events, followed from before the operation is asked for, so that none is missed.
pub struct Following {
    machine: String,
    events: tonic::Streaming<cluster_api::Event>,
    last: Option<u64>,
}

pub async fn follow(control: &mut Control, machine: &str) -> Result<Following, Failure> {
    let events = open(control, machine, None).await?;
    Ok(Following {
        machine: machine.to_owned(),
        events,
        last: None,
    })
}

async fn open(
    control: &mut Control,
    machine: &str,
    after: Option<u64>,
) -> Result<tonic::Streaming<cluster_api::Event>, Failure> {
    let request = cluster_api::EventsRequest {
        after,
        follow: Some(true),
        machine: Some(machine.to_owned()),
        node: None,
    };
    Ok(control.cluster.events(request).await?.into_inner())
}

pub struct Arrived {
    machine: String,
    phase: Phase,
    on: Option<String>,
}

impl Arrived {
    pub fn json(&self) -> Json {
        let mut answer = json!({ "machine": self.machine, "phase": phase_word(self.phase) });
        if let Some(on) = &self.on {
            answer["on"] = on.clone().into();
        }
        Json::from(answer)
    }

    pub fn phase_view(&self) -> View {
        View::Text(format!(
            "The machine {} is {}.",
            self.machine,
            phase_word(self.phase)
        ))
    }

    pub fn on_view(&self) -> View {
        View::Text(format!(
            "The machine {} is on {}.",
            self.machine,
            self.on.as_deref().unwrap_or("no worker")
        ))
    }
}

fn arrived(placed: &Placed, until: Until) -> Option<Arrived> {
    let here = match until {
        Until::Phase(wanted) => placed.phase() == wanted,
        Until::Moved => placed.moving.is_none() && placed.phase() == Phase::Running,
    };
    here.then(|| Arrived {
        machine: placed.id.clone(),
        phase: placed.phase(),
        on: placed.on.clone(),
    })
}

fn called_off(machine: &str, off: &cluster_api::MachineCalledOff) -> Failure {
    let doing = match off.doing() {
        machine_called_off::Doing::Move => "move",
        machine_called_off::Doing::Hibernation => "hibernation",
    };
    Failure::new(Class::Conflict, "the operation was called off")
        .detail("machine", machine)
        .detail("doing", doing)
        .detail("why", off.why.clone())
}

impl Following {
    /// Waits until the machine is there, saying what is being done and, whenever it changes, what the machine waits
    /// for. The machine is read once at the start and again whenever an event about it arrives; a lost stream is
    /// followed again from the last event seen.
    pub async fn until(
        mut self,
        control: &mut Control,
        out: Out,
        doing: &str,
        until: Until,
    ) -> Result<Arrived, Failure> {
        out.status(Status::Doing, doing);
        let mut said: Option<String> = None;
        loop {
            let placed = self.read(control).await?;
            if let Some(there) = arrived(&placed, until) {
                return Ok(there);
            }
            if placed.waiting.is_some() && placed.waiting != said {
                said.clone_from(&placed.waiting);
                if let Some(waiting) = &said {
                    out.status(Status::Doing, &format!("Waiting for: {waiting}"));
                }
            }
            self.next(control).await?;
        }
    }

    async fn read(&self, control: &mut Control) -> Result<Placed, Failure> {
        let request = api::GetRequest {
            machine: self.machine.clone(),
        };
        Ok(control.machine.get(request).await?.into_inner())
    }

    /// The next event about the machine; a call-off ends the wait.
    async fn next(&mut self, control: &mut Control) -> Result<(), Failure> {
        let event = match self.events.message().await {
            Ok(Some(event)) => event,
            Ok(None) | Err(_) => {
                self.events = open(control, &self.machine, self.last).await?;
                return Ok(());
            }
        };
        self.last = Some(event.at);
        match event.what {
            Some(What::MachineCalledOff(off)) => Err(called_off(&self.machine, &off)),
            _ => Ok(()),
        }
    }
}
