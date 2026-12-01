use std::process::Command;

fn main() {
    println!("cargo::rerun-if-env-changed=VIRTAX_BUILD");
    println!("cargo::rerun-if-changed=../.git/HEAD");
    let build = std::env::var("VIRTAX_BUILD")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "--short=12", "HEAD"])
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
                .map(|output| output.trim().to_owned())
                .filter(|output| !output.is_empty())
        })
        .unwrap_or_else(|| "dev".to_owned());
    println!("cargo::rustc-env=VIRTAX_PROGRAM_BUILD={build}");
}
