use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use virtax_vmm as vmm;

use crate::vmm::Orders;

const ALREADY_THERE: &str = "virtax.vmm.AlreadyThere";

/// Every regular file under `root`, with the path under `root` it has.
fn files(root: &Path) -> anyhow::Result<Vec<(PathBuf, String)>> {
    let mut found = Vec::new();
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let mut entries: Vec<_> = fs::read_dir(&directory)
            .with_context(|| format!("{} cannot be read", directory.display()))?
            .collect::<Result<_, _>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let kind = entry.file_type()?;
            let path = entry.path();
            if kind.is_dir() {
                directories.push(path);
            } else if kind.is_file() {
                let at = path
                    .strip_prefix(root)?
                    .to_str()
                    .with_context(|| format!("{} is no UTF-8 path", path.display()))?
                    .to_owned();
                found.push((path, at));
            }
        }
    }
    Ok(found)
}

/// Adds every regular file of the assets part `root` to the assets of the
/// machine of `orders`, at the same path; a file already there is left as it
/// is. Directories come with their files, and symlinks are not added.
pub async fn gain(orders: &mut Orders, root: &Path) -> anyhow::Result<usize> {
    let mut gained = 0;
    for (file, at) in files(root)? {
        let answer = orders
            .gain(vmm::GainRequest {
                file: file.display().to_string(),
                at: at.clone(),
            })
            .await;
        match answer {
            Ok(_) => gained += 1,
            Err(status)
                if virtax_program::failure_detail::<vmm::AlreadyThere>(&status, ALREADY_THERE)
                    .is_some() => {}
            Err(status) => {
                return Err(anyhow::anyhow!(
                    "{at} could not be gained: {}",
                    status.message()
                ));
            }
        }
    }
    Ok(gained)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::{Arc, Mutex};

    use tokio_util::sync::CancellationToken;
    use tonic::{Request, Response, Status};
    use vmm::vmm_server::{Vmm, VmmServer};

    use super::*;

    #[derive(Clone, Default)]
    struct Gaining(Arc<Mutex<BTreeSet<String>>>);

    #[tonic::async_trait]
    impl Vmm for Gaining {
        async fn gain(
            &self,
            request: Request<vmm::GainRequest>,
        ) -> Result<Response<vmm::Busy>, Status> {
            let request = request.into_inner();
            if !self.0.lock().unwrap().insert(request.at.clone()) {
                return Err(virtax_program::failure(
                    tonic::Code::FailedPrecondition,
                    "already there",
                    ALREADY_THERE,
                    &vmm::AlreadyThere { at: request.at },
                ));
            }
            Ok(Response::new(vmm::Busy::default()))
        }
    }

    #[tokio::test]
    async fn every_file_of_a_part_is_gained_once_and_gaining_again_changes_nothing() {
        let part = tempfile::tempdir().unwrap();
        fs::create_dir_all(part.path().join("services/echo/bin")).unwrap();
        fs::write(part.path().join("services/echo.json"), "{}").unwrap();
        fs::write(part.path().join("services/echo/bin/service"), "program").unwrap();
        std::os::unix::fs::symlink("service", part.path().join("services/echo/bin/alias")).unwrap();
        let socket = tempfile::tempdir().unwrap();
        let at = socket.path().join("vmm.sock");
        let gaining = Gaining::default();
        let stop = CancellationToken::new();
        let (serving, until) = (at.clone(), stop.clone());
        let server = VmmServer::new(gaining.clone());
        tokio::spawn(async move {
            virtax_program::serve_unix(
                tonic::transport::Server::builder().add_service(server),
                &serving,
                until,
            )
            .await
        });
        let mut orders = crate::vmm::connect(&at).await.unwrap();
        assert_eq!(gain(&mut orders, part.path()).await.unwrap(), 2);
        assert_eq!(
            gaining
                .0
                .lock()
                .unwrap()
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
            ["services/echo.json", "services/echo/bin/service"]
        );
        assert_eq!(gain(&mut orders, part.path()).await.unwrap(), 0);
        stop.cancel();
    }
}
