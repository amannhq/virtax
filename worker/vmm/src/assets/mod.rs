pub mod erofs;
pub mod tree;

use std::fs::OpenOptions;
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub use erofs::{Image, Refused, Room, Unwritable};
pub use tree::{Meta, Node, Unreadable};

pub const CACHE: &str = "/run/virtax/assets";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assets {
    pub from: Vec<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
pub enum Unmade {
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
    #[error(transparent)]
    Unwritable(#[from] Unwritable),
    #[error("cannot keep the assets in {path}")]
    Cache {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Assets {
    pub fn image(&self, cache: &Path) -> Result<PathBuf, Unmade> {
        let tree = Node::merged(&self.from)?;
        let name = hex(&tree.digest()?);
        let path = cache.join(format!("{name}.erofs"));
        if path.exists() {
            tracing::debug!(image = %path.display(), "the assets are already made");
            return Ok(path);
        }
        let kept = |error| Unmade::Cache {
            path: cache.to_path_buf(),
            error,
        };
        std::fs::create_dir_all(cache).map_err(kept)?;
        let making = cache.join(format!(".{name}.{}", std::process::id()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o444)
            .open(&making)
            .map_err(kept)?;
        let made = Image::create(&tree, Room::default(), 0, &file)
            .map_err(Unmade::from)
            .and_then(|image| {
                file.sync_all().map_err(kept)?;
                std::fs::rename(&making, &path).map_err(kept)?;
                Ok(image)
            });
        if made.is_err() {
            let _ = std::fs::remove_file(&making);
        }
        let image = made?;
        tracing::info!(image = %path.display(), bytes = image.bytes(), "the assets are made");
        Ok(path)
    }
}

#[cfg(test)]
mod tests;
