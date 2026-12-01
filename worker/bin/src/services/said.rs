use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use crate::names::MachineId;

type Report = Box<dyn Fn(&MachineId, &str) + Send + Sync>;

/// Where a machine's reason is told to the cluster; once set, it stays.
fn reporter() -> &'static OnceLock<Report> {
    static REPORT: OnceLock<Report> = OnceLock::new();
    &REPORT
}

/// Has every reason a machine waits, and its end, told to the cluster as the
/// machine's `waiting`, besides the worker's log. An empty reason says that
/// what was said before is over.
pub fn report_with(report: impl Fn(&MachineId, &str) + Send + Sync + 'static) {
    let _ = reporter().set(Box::new(report));
}

fn report(machine: &MachineId, why: &str) {
    if let Some(report) = reporter().get() {
        report(machine, why);
    }
}

/// The reason last said for each thing that waits, so that a reason is said
/// once, and again only when it changes.
fn last() -> &'static Mutex<BTreeMap<String, String>> {
    static LAST: OnceLock<Mutex<BTreeMap<String, String>>> = OnceLock::new();
    LAST.get_or_init(Mutex::default)
}

fn new(key: String, why: &str) -> bool {
    last().lock().is_ok_and(|mut last| {
        let changed = last.get(&key).is_none_or(|before| before != why);
        if changed {
            last.insert(key, why.to_owned());
        }
        changed
    })
}

fn over(key: &str) -> bool {
    last()
        .lock()
        .is_ok_and(|mut last| last.remove(key).is_some())
}

/// Says why a guest service of `machine` cannot be started. This is the one
/// place it is said: in the worker's log, and to the cluster as the machine's
/// `waiting`.
pub fn machine_waits(machine: &MachineId, why: &str) {
    if new(format!("machine {machine}"), why) {
        tracing::warn!(%machine, why, "a guest service of the machine cannot be started");
        report(machine, why);
    }
}

/// Says that nothing holds `machine`'s guest services back any more, when
/// something was said to.
pub fn machine_goes_on(machine: &MachineId) {
    if over(&format!("machine {machine}")) {
        tracing::info!(%machine, "the machine's guest services can all be started");
        report(machine, "");
    }
}

/// Says why a host service cannot start; like [`machine_waits`], the one place
/// it is said.
pub fn host_service_waits(service: &str, why: &str) {
    if new(format!("host service {service}"), why) {
        tracing::warn!(service, why, "a host service cannot start");
    }
}

/// Says that nothing holds `service` back any more.
pub fn host_service_goes_on(service: &str) {
    if over(&format!("host service {service}")) {
        tracing::info!(service, "a host service can start again");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reported() -> &'static Mutex<Vec<(String, String)>> {
        static REPORTED: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();
        REPORTED.get_or_init(Mutex::default)
    }

    #[test]
    fn a_reason_is_told_once_again_when_it_changes_and_its_end_once() {
        report_with(|machine, why| {
            reported()
                .lock()
                .unwrap()
                .push((machine.to_string(), why.to_owned()));
        });
        let machine = MachineId::from("mch_said_once");
        machine_goes_on(&machine);
        machine_waits(&machine, "the files of try-echo are not on this worker yet");
        machine_waits(&machine, "the files of try-echo are not on this worker yet");
        machine_waits(&machine, "the files of try-echo could not be added");
        machine_goes_on(&machine);
        machine_goes_on(&machine);
        let told: Vec<String> = reported()
            .lock()
            .unwrap()
            .iter()
            .filter(|(by, _)| by == "mch_said_once")
            .map(|(_, why)| why.clone())
            .collect();
        assert_eq!(
            told,
            [
                "the files of try-echo are not on this worker yet",
                "the files of try-echo could not be added",
                ""
            ]
        );
    }
}
