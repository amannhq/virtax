#![allow(dead_code)]

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use virtax_program::testing::{self, Running};

pub struct Assets {
    pub directory: tempfile::TempDir,
    pub library: String,
}

pub fn root() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_virtax-init"))
}

pub fn built_library() -> PathBuf {
    let library = root().with_file_name("libvirtax_init.so");
    assert!(
        library.exists(),
        "{} is missing: cargo test does not build a cdylib, so run cargo build first",
        library.display()
    );
    library
}

pub fn put(directory: &Path, bytes: &[u8]) -> String {
    let name: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    std::fs::write(directory.join("init").join(&name), bytes).expect("the assets take a file");
    name
}

pub fn assets() -> Assets {
    let directory = tempfile::tempdir().expect("a directory for the assets");
    std::fs::create_dir(directory.path().join("init")).expect("the assets take a directory");
    let library = put(
        directory.path(),
        &std::fs::read(built_library()).expect("the library is readable"),
    );
    Assets { directory, library }
}

pub async fn start(assets: &Assets) -> (Running, tonic::transport::Channel) {
    let at = assets.directory.path().join("channel");
    let mut running = Running::start(
        root().to_str().expect("a path in UTF-8"),
        &[
            "--library",
            &assets.library,
            "--assets",
            assets.directory.path().to_str().expect("a path in UTF-8"),
            "--unix",
            at.to_str().expect("a path in UTF-8"),
        ],
    );
    let channel = testing::unix(&mut running, &at).await;
    (running, channel)
}
