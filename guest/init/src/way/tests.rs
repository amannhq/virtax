use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use super::directory;

fn opened(root: &Path) -> OwnedFd {
    nix::fcntl::open(
        root,
        nix::fcntl::OFlag::O_PATH | nix::fcntl::OFlag::O_DIRECTORY,
        nix::sys::stat::Mode::empty(),
    )
    .expect("the root opens")
}

fn is_root() -> bool {
    std::fs::metadata("/proc/self").is_ok_and(|me| me.uid() == 0)
}

#[test]
fn a_way_that_is_missing_is_made() {
    let root = tempfile::tempdir().expect("a machine's root");
    directory(&opened(root.path()), b"run/secrets/deep").expect("the way is made");
    assert!(root.path().join("run/secrets/deep").is_dir());
}

#[test]
fn a_link_on_the_way_in_a_directory_someone_other_than_root_can_change_is_not_followed() {
    let root = tempfile::tempdir().expect("a machine's root");
    std::fs::create_dir_all(root.path().join("home/ada")).expect("a home");
    std::fs::create_dir(root.path().join("etc")).expect("etc");
    std::os::unix::fs::symlink("../../etc", root.path().join("home/ada/.config"))
        .expect("a link put on the way");
    let refused = directory(&opened(root.path()), b"home/ada/.config/app")
        .expect_err("the way cannot be trusted");
    assert!(
        refused.to_string().contains("cannot be trusted"),
        "{refused}"
    );
    assert_eq!(
        std::fs::read_dir(root.path().join("etc"))
            .expect("etc")
            .count(),
        0,
        "nothing is made where the link points"
    );
}

#[test]
fn a_file_on_the_way_is_not_a_directory() {
    let root = tempfile::tempdir().expect("a machine's root");
    std::fs::write(root.path().join("run"), b"").expect("a file in the way");
    let refused = directory(&opened(root.path()), b"run/secrets").expect_err("not a directory");
    assert!(refused.to_string().contains("not a directory"), "{refused}");
}

#[test]
#[ignore = "needs root: ./check runs it with sudo"]
fn as_root_a_link_in_a_directory_only_root_can_change_is_followed_from_the_machines_root() {
    assert!(is_root(), "the directories must be root's");
    let root = tempfile::tempdir().expect("a machine's root");
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o755))
        .expect("root's, 0755");
    for made in ["var", "run", "srv/data"] {
        std::fs::create_dir_all(root.path().join(made)).expect("a directory of root's");
    }
    std::os::unix::fs::symlink("../run", root.path().join("var/run")).expect("a relative link");
    std::os::unix::fs::symlink("/srv/data", root.path().join("var/data"))
        .expect("a link from the machine's root");
    let top = opened(root.path());
    let run = directory(&top, b"var/run/secrets").expect("the link is followed");
    let data = directory(&top, b"var/data/app").expect("the link is followed");
    drop((run, data));
    assert!(root.path().join("run/secrets").is_dir());
    assert!(
        root.path().join("srv/data/app").is_dir(),
        "an absolute link is followed from the machine's root, not the host's"
    );
}
