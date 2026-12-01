use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use crate::names::MachineId;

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

fn over(key: &str) {
    if let Ok(mut last) = last().lock() {
        last.remove(key);
    }
}

/// Says why a guest service of `machine` cannot be started. This is the one
/// place it is said: in the worker's log for now, and as the machine's
/// `waiting` in the cluster once the report exists.
pub fn machine_waits(machine: &MachineId, why: &str) {
    if new(format!("machine {machine}"), why) {
        tracing::warn!(%machine, why, "a guest service of the machine cannot be started");
    }
}

/// Says that nothing holds `machine`'s guest services back any more.
pub fn machine_goes_on(machine: &MachineId) {
    over(&format!("machine {machine}"));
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
    over(&format!("host service {service}"));
}
