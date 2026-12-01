use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Gauge, Histogram};
use virtax_program::telemetry::metrics::worker;

use crate::state::Phase;
use virtax_cluster::Usage;

struct Instruments {
    cpu_busy: Gauge<f64>,
    load: Gauge<f64>,
    memory_total: Gauge<u64>,
    memory_in_use: Gauge<u64>,
    memory_reclaimable: Gauge<u64>,
    memory_put_away: Gauge<u64>,
    put_away_room: Gauge<u64>,
    machines: Gauge<u64>,
    vmm_start: Histogram<f64>,
    begin: Histogram<f64>,
    image_convert: Histogram<f64>,
}

static INSTRUMENTS: LazyLock<Instruments> = LazyLock::new(|| {
    let meter = opentelemetry::global::meter("virtax-worker");
    Instruments {
        cpu_busy: meter.f64_gauge(worker::CPU_BUSY).with_unit("1").build(),
        load: meter.f64_gauge(worker::LOAD).with_unit("1").build(),
        memory_total: meter
            .u64_gauge(worker::MEMORY_TOTAL)
            .with_unit("By")
            .build(),
        memory_in_use: meter
            .u64_gauge(worker::MEMORY_IN_USE)
            .with_unit("By")
            .build(),
        memory_reclaimable: meter
            .u64_gauge(worker::MEMORY_RECLAIMABLE)
            .with_unit("By")
            .build(),
        memory_put_away: meter
            .u64_gauge(worker::MEMORY_PUT_AWAY)
            .with_unit("By")
            .build(),
        put_away_room: meter
            .u64_gauge(worker::MEMORY_PUT_AWAY_ROOM)
            .with_unit("By")
            .build(),
        machines: meter
            .u64_gauge(worker::MACHINES)
            .with_unit("{machine}")
            .build(),
        vmm_start: meter
            .f64_histogram(worker::VMM_START_DURATION)
            .with_unit("s")
            .build(),
        begin: meter
            .f64_histogram(worker::MACHINE_BEGIN_DURATION)
            .with_unit("s")
            .build(),
        image_convert: meter
            .f64_histogram(worker::IMAGE_CONVERT_DURATION)
            .with_unit("s")
            .build(),
    }
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Error,
}

impl Outcome {
    pub fn of<T, E>(result: &Result<T, E>) -> Self {
        match result {
            Ok(_) => Self::Ok,
            Err(_) => Self::Error,
        }
    }

    fn attribute(self) -> KeyValue {
        KeyValue::new(
            "virtax.outcome",
            match self {
                Self::Ok => "ok",
                Self::Error => "error",
            },
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineKind {
    Oci,
    Efi,
    Kernel,
}

impl MachineKind {
    fn name(self) -> &'static str {
        match self {
            Self::Oci => "oci",
            Self::Efi => "efi",
            Self::Kernel => "kernel",
        }
    }
}

pub fn usage(usage: &Usage) {
    let at = &*INSTRUMENTS;
    at.cpu_busy.record(usage.cpu, &[]);
    at.load.record(usage.load, &[]);
    at.memory_total.record(usage.memory_total, &[]);
    if let Some(in_use) = usage.memory_in_use {
        at.memory_in_use.record(in_use, &[]);
    }
    if let Some(reclaimable) = usage.memory_reclaimable {
        at.memory_reclaimable.record(reclaimable, &[]);
    }
    if let Some(put_away) = usage.memory_put_away {
        at.memory_put_away.record(put_away, &[]);
    }
    if let Some(room) = usage.put_away_room {
        at.put_away_room.record(room, &[]);
    }
}

pub fn machines(phases: impl IntoIterator<Item = Phase>) {
    let (mut running, mut paused, mut hibernated, mut stopped) = (0, 0, 0, 0);
    for phase in phases {
        match phase {
            Phase::Running => running += 1,
            Phase::Paused => paused += 1,
            Phase::Hibernated => hibernated += 1,
            Phase::Stopped => stopped += 1,
        }
    }
    for (phase, count) in [
        ("running", running),
        ("paused", paused),
        ("hibernated", hibernated),
        ("stopped", stopped),
    ] {
        INSTRUMENTS
            .machines
            .record(count, &[KeyValue::new("virtax.machine.phase", phase)]);
    }
}

pub fn vmm_started(since: Instant, kind: MachineKind, outcome: Outcome) {
    INSTRUMENTS.vmm_start.record(
        since.elapsed().as_secs_f64(),
        &[
            KeyValue::new("virtax.machine.kind", kind.name()),
            outcome.attribute(),
        ],
    );
}

pub fn image_converted(since: Instant, outcome: Outcome) {
    INSTRUMENTS
        .image_convert
        .record(since.elapsed().as_secs_f64(), &[outcome.attribute()]);
}

pub fn begun(since: Instant, outcome: Outcome) {
    INSTRUMENTS
        .begin
        .record(since.elapsed().as_secs_f64(), &[outcome.attribute()]);
}

#[derive(Debug, Default)]
pub struct Beginning(Mutex<Option<Instant>>);

impl Beginning {
    pub fn since(since: Option<Instant>) -> Self {
        Self(Mutex::new(since))
    }

    pub fn answered(&self) {
        let since = self.0.lock().ok().and_then(|mut since| since.take());
        if let Some(since) = since {
            begun(since, Outcome::Ok);
        }
    }
}

impl Drop for Beginning {
    fn drop(&mut self) {
        if let Some(since) = self.0.get_mut().ok().and_then(Option::take) {
            begun(since, Outcome::Error);
        }
    }
}
