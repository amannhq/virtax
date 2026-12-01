use std::path::{Path, PathBuf};
use std::process::Command;

fn git_dir(repository: &Path) -> Option<PathBuf> {
    let dot = repository.join(".git");
    if dot.is_dir() {
        return Some(dot);
    }
    let pointer = std::fs::read_to_string(&dot).ok()?;
    let gitdir = pointer.strip_prefix("gitdir:")?.trim();
    Some(repository.join(gitdir))
}

fn watch(path: &Path) {
    if path.exists() {
        println!("cargo::rerun-if-changed={}", path.display());
    }
}

fn watch_head(git: &Path) {
    let head = git.join("HEAD");
    watch(&head);
    watch(&git.join("logs").join("HEAD"));
    let common = std::fs::read_to_string(git.join("commondir"))
        .map_or_else(|_| git.to_owned(), |common| git.join(common.trim()));
    watch(&common.join("packed-refs"));
    if let Some(reference) = std::fs::read_to_string(&head)
        .ok()
        .and_then(|head| head.strip_prefix("ref:").map(|to| to.trim().to_owned()))
    {
        watch(&git.join(&reference));
        watch(&common.join(&reference));
    }
}

fn main() {
    println!("cargo::rerun-if-env-changed=VIRTAX_BUILD");
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    if let Some(git) = manifest.parent().and_then(git_dir) {
        watch_head(&git);
    }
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
