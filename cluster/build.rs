use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

fn files(under: &Path, into: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(under)? {
        let path = entry?.path();
        if path.is_dir() {
            files(&path, into)?;
        } else {
            into.push(path);
        }
    }
    Ok(())
}

fn build() -> Result<String, Box<dyn std::error::Error>> {
    let mut found = Vec::new();
    for under in ["src", "proto", "../machine/proto"] {
        files(Path::new(under), &mut found)?;
    }
    found.sort();
    let mut hash = Sha256::new();
    for path in found {
        hash.update(path.to_string_lossy().as_bytes());
        hash.update(std::fs::read(&path)?);
    }
    Ok(hash
        .finalize()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=proto");
    println!("cargo::rerun-if-changed=../machine/proto");
    println!("cargo::rerun-if-changed=src");
    println!("cargo::rustc-env=VIRTAX_CLUSTER_BUILD={}", build()?);
    let files = protox::compile(
        [
            "virtax/cluster/cluster.proto",
            "virtax/cluster/ingress.proto",
            "virtax/cluster/services.proto",
            "virtax/cluster/hosted.proto",
            "virtax/cluster/access.proto",
            "virtax/cluster/storage.proto",
            "virtax/cluster/replica.proto",
            "virtax/cluster/nodes.proto",
            "virtax/cluster/changes.proto",
        ],
        ["proto", "../machine/proto"],
    )?;
    methods(&files)?;
    tonic_prost_build::configure()
        .generate_default_stubs(true)
        .extern_path(".virtax.machine", "::virtax_machine::proto")
        .compile_fds(files)?;
    Ok(())
}

fn methods(files: &protox::prost_reflect::prost_types::FileDescriptorSet) -> std::io::Result<()> {
    let mut table = String::from("&[\n");
    for file in &files.file {
        for service in &file.service {
            table.push_str(&format!(
                "    (\"{}.{}\", &[",
                file.package(),
                service.name()
            ));
            for method in &service.method {
                table.push_str(&format!("\"{}\", ", method.name()));
            }
            table.push_str("]),\n");
        }
    }
    table.push(']');
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out.join("methods.rs"), table)
}
