use std::path::{Path, PathBuf};
use std::process::Command;

const PAGE: &str = "../spa";
const PROTOS: [&str; 3] = [
    "../../control/api/proto",
    "../../machine/proto",
    "../../cluster/proto",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    describe_control(&out)?;
    let built = out.join("page");
    if built.exists() {
        std::fs::remove_dir_all(&built)?;
    }
    std::fs::create_dir_all(&built)?;
    if std::env::var("PROFILE")? == "release" {
        build_page(Path::new(PAGE), &built)?;
    }
    Ok(())
}

fn describe_control(out: &Path) -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    let mut files = Vec::new();
    for root in PROTOS {
        println!("cargo::rerun-if-changed={root}");
        protos(Path::new(root), Path::new(root), &mut files)?;
    }
    files.sort();
    let described = protox::compile(&files, PROTOS)?;
    std::fs::write(
        out.join("control.bin"),
        prost::Message::encode_to_vec(&described),
    )?;
    Ok(())
}

fn protos(
    root: &Path,
    directory: &Path,
    found: &mut Vec<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            protos(root, &path, found)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension == "proto")
        {
            found.push(path.strip_prefix(root)?.to_path_buf());
        }
    }
    Ok(())
}

fn build_page(page: &Path, built: &Path) -> Result<(), Box<dyn std::error::Error>> {
    for watched in [
        "src",
        "index.html",
        "package.json",
        "bun.lock",
        "tsconfig.json",
        "vite.config.ts",
    ] {
        println!("cargo::rerun-if-changed={}", page.join(watched).display());
    }
    run(Command::new("bun")
        .current_dir(page)
        .args(["install", "--frozen-lockfile"]))?;
    run(Command::new("bun")
        .current_dir(page)
        .args(["run", "build", "--", "--emptyOutDir", "--outDir"])
        .arg(built))
}

fn run(command: &mut Command) -> Result<(), Box<dyn std::error::Error>> {
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{command:?} failed: {status}").into())
    }
}
