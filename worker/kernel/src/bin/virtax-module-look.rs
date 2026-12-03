//! Prints what the loaded host module holds, read only, as one line of JSON:
//! `held` gives its totals and ABI number; `regions` gives each region, with
//! the machine whose memory it lies in, and each machine's pages in memory
//! and put away. Run as root on a worker; it changes nothing.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::ExitCode;

use virtax_host_module::{Control, module_abi};

fn held(control: &Control) -> Result<String, String> {
    let held = control.held().map_err(|error| format!("held: {error}"))?;
    let abi = module_abi()
        .map_err(|error| format!("abi: {error}"))?
        .map_or("null".into(), |abi| abi.to_string());
    Ok(format!(
        "{{\"abi\":{abi},\"in_memory\":{},\"put_away\":{},\"room\":{},\"layers\":{},\"regions\":{}}}",
        held.in_memory.0, held.put_away.0, held.room.0, held.layers, held.regions
    ))
}

/// The machine a memory belongs to: the worker names it virtax-<machine>.
fn machine(memory: &str) -> Option<&str> {
    memory.strip_prefix("virtax-")
}

fn regions(control: &Control) -> Result<String, String> {
    let listed = control
        .regions()
        .map_err(|error| format!("regions: {error}"))?
        .ok_or("this module cannot list its regions (ABI 1)")?;
    let mut machines: BTreeMap<&str, (u64, u64, u64)> = BTreeMap::new();
    let mut out = String::from("{\"regions\":[");
    for (index, entry) in listed.iter().enumerate() {
        let memory = entry.memory.as_ref().map(|memory| memory.as_str());
        let owner = memory.and_then(machine);
        if let Some(owner) = owner {
            let sums = machines.entry(owner).or_default();
            sums.0 += entry.held.0;
            sums.1 += entry.away.0;
            sums.2 += entry.size.0;
        }
        let _ = write!(
            out,
            "{}{{\"region\":\"{}\",\"own\":\"{}\",\"memory\":{},\"machine\":{},\"size\":{},\"held\":{},\"away\":{},\"taken\":{},\"mapped\":{}}}",
            if index == 0 { "" } else { "," },
            entry.region,
            entry.own,
            memory.map_or("null".into(), |memory| format!("\"{memory}\"")),
            owner.map_or("null".into(), |owner| format!("\"{owner}\"")),
            entry.size.0,
            entry.held.0,
            entry.away.0,
            entry.taken,
            entry.mapped
        );
    }
    out.push_str("],\"machines\":{");
    for (index, (owner, (held, away, size))) in machines.iter().enumerate() {
        let _ = write!(
            out,
            "{}\"{owner}\":{{\"size\":{size},\"held\":{held},\"away\":{away}}}",
            if index == 0 { "" } else { "," }
        );
    }
    out.push_str("}}");
    Ok(out)
}

fn main() -> ExitCode {
    let what = std::env::args().nth(1);
    let control = match Control::open() {
        Ok(control) => control,
        Err(error) => {
            eprintln!("error: the host module's control device does not open: {error}");
            return ExitCode::FAILURE;
        }
    };
    let answer = match what.as_deref() {
        Some("held") => held(&control),
        Some("regions") => regions(&control),
        _ => {
            eprintln!("usage: virtax-module-look held|regions");
            return ExitCode::from(2);
        }
    };
    match answer {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
