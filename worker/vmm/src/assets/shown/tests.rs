use std::fs;
use std::path::Path;
use std::process::Command;

use super::*;
use crate::assets::Assets;

fn sample(root: &Path) {
    fs::create_dir_all(root.join("init/lib")).expect("dirs");
    fs::write(root.join("init/root"), vec![7u8; 5000]).expect("write");
    fs::write(root.join("init/lib/libc.so.6"), vec![3u8; 9000]).expect("write");
}

fn seen(mapping: &Mapping) -> Vec<u8> {
    let mut bytes = vec![0; usize::try_from(mapping.bytes()).expect("fits")];
    mapping
        .0
        .get_slice(0, bytes.len())
        .expect("inside")
        .copy_to(&mut bytes);
    bytes
}

fn extracted(image: &[u8], path: &Path) -> Option<Vec<u8>> {
    let directory = tempfile::tempdir().expect("a directory");
    let file = directory.path().join("image");
    fs::write(&file, image).expect("write");
    let target = directory.path().join("x");
    let status = Command::new("fsck.erofs")
        .arg(format!("--extract={}", target.display()))
        .arg(&file)
        .status()
        .expect("fsck.erofs from erofs-utils runs");
    assert!(status.success(), "fsck.erofs finds the image sound");
    fs::read(target.join(path)).ok()
}

struct Made {
    _source: tempfile::TempDir,
    cache: tempfile::TempDir,
    assets: Assets,
    gained: tempfile::TempDir,
}

fn made() -> Made {
    let source = tempfile::tempdir().expect("a directory");
    sample(source.path());
    Made {
        assets: Assets {
            from: vec![source.path().to_path_buf()],
        },
        _source: source,
        cache: tempfile::tempdir().expect("a directory"),
        gained: tempfile::tempdir().expect("a directory"),
    }
}

impl Made {
    fn file(&self, name: &str, contents: &[u8]) -> PathBuf {
        let path = self.gained.path().join(name);
        fs::write(&path, contents).expect("write");
        path
    }

    fn image(&self) -> PathBuf {
        self.assets.image(self.cache.path()).expect("made")
    }
}

fn at(path: &str) -> Within {
    path.parse().expect("inside the assets")
}

#[test]
fn a_gained_file_is_seen_in_that_machines_mapping_only() {
    let made = made();
    let mut first = made.assets.shown(made.cache.path()).expect("shown");
    let second = made.assets.shown(made.cache.path()).expect("shown");
    let cached = fs::read(made.image()).expect("read");
    let library = b"a newer library\n".repeat(1000);
    first
        .gain(&made.file("library", &library), &at("init/0123abcd"))
        .expect("gained");
    first
        .gain(&made.file("db", b"a service"), &at("services/db/bin/db"))
        .expect("gained");
    let mine = seen(&first.mapping());
    assert_eq!(extracted(&mine, Path::new("init/0123abcd")), Some(library));
    assert_eq!(
        extracted(&mine, Path::new("services/db/bin/db")),
        Some(b"a service".to_vec())
    );
    assert_eq!(
        extracted(&mine, Path::new("init/root")),
        Some(vec![7u8; 5000])
    );
    let theirs = seen(&second.mapping());
    assert_eq!(theirs, cached);
    assert_eq!(extracted(&theirs, Path::new("init/0123abcd")), None);
    assert_eq!(fs::read(made.image()).expect("read"), cached);
}

#[test]
fn the_same_gains_on_a_fresh_mapping_make_the_same_bytes() {
    let made = made();
    let library = made.file("library", b"a library");
    let service = made.file("service", b"a service");
    let gained = || {
        let mut shown = made.assets.shown(made.cache.path()).expect("shown");
        shown.gain(&library, &at("init/abcd")).expect("gained");
        shown
            .gain(&service, &at("services/web/run"))
            .expect("gained");
        seen(&shown.mapping())
    };
    assert_eq!(gained(), gained());
}

#[test]
fn a_file_cannot_be_gained_where_one_is_already() {
    let made = made();
    let mut shown = made.assets.shown(made.cache.path()).expect("shown");
    let file = made.file("x", b"x");
    let before = seen(&shown.mapping());
    for taken in ["init/root", "init/root/below", "init/lib"] {
        assert!(
            matches!(shown.gain(&file, &at(taken)), Err(Ungained::AlreadyThere)),
            "{taken}"
        );
    }
    assert_eq!(seen(&shown.mapping()), before);
    shown.gain(&file, &at("init/new")).expect("gained");
    assert!(matches!(
        shown.gain(&file, &at("init/new")),
        Err(Ungained::AlreadyThere)
    ));
}

#[test]
fn a_file_that_cannot_be_read_is_not_gained() {
    let made = made();
    let mut shown = made.assets.shown(made.cache.path()).expect("shown");
    assert!(matches!(
        shown.gain(&made.gained.path().join("missing"), &at("init/x")),
        Err(Ungained::Unreadable { .. })
    ));
    assert!(matches!(
        shown.gain(made.gained.path(), &at("init/x")),
        Err(Ungained::Unreadable { .. })
    ));
}

#[test]
fn only_a_path_inside_the_assets_is_a_place() {
    for good in ["init/abc", "a", "services/web/bin/run", "-x/..y"] {
        assert!(good.parse::<Within>().is_ok(), "{good}");
    }
    let long = "x".repeat(256);
    for bad in [
        "",
        "/init/abc",
        "init/",
        "init//abc",
        "./init",
        "init/../x",
        "..",
        "a\0b",
        long.as_str(),
    ] {
        assert!(bad.parse::<Within>().is_err(), "{bad:?}");
    }
}
