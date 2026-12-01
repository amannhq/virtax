use std::io;
use std::path::Path;

const C_UTF8: &str = "usr/lib/locale/C.utf8";

#[derive(Debug, PartialEq, Eq)]
pub enum Wrote {
    Nothing,
    Conf,
    ConfAndDefault,
}

pub fn ensure(root: &Path) -> io::Result<Wrote> {
    if !root.join(C_UTF8).is_dir() {
        return Ok(Wrote::Nothing);
    }
    let conf = root.join("etc/locale.conf");
    let directory = root.join("etc/default");
    let default = directory.join("locale");
    if conf.symlink_metadata().is_ok() || default.metadata().is_ok() {
        return Ok(Wrote::Nothing);
    }
    std::fs::write(&conf, "LANG=C.UTF-8\n")?;
    if directory.is_dir() && default.symlink_metadata().is_err() {
        std::os::unix::fs::symlink("../locale.conf", &default)?;
        return Ok(Wrote::ConfAndDefault);
    }
    Ok(Wrote::Conf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(c_utf8: bool, default: bool) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("etc")).unwrap();
        if default {
            std::fs::create_dir_all(root.path().join("etc/default")).unwrap();
        }
        if c_utf8 {
            std::fs::create_dir_all(root.path().join(C_UTF8)).unwrap();
        }
        root
    }

    #[test]
    fn an_image_that_chose_no_locale_gets_c_utf_8_as_takeoff_gives_it() {
        let root = image(true, true);
        assert_eq!(ensure(root.path()).unwrap(), Wrote::ConfAndDefault);
        assert_eq!(
            std::fs::read_to_string(root.path().join("etc/default/locale")).unwrap(),
            "LANG=C.UTF-8\n"
        );
        assert_eq!(
            std::fs::read_link(root.path().join("etc/default/locale")).unwrap(),
            Path::new("../locale.conf")
        );
        assert_eq!(ensure(root.path()).unwrap(), Wrote::Nothing);
    }

    #[test]
    fn without_etc_default_only_locale_conf_is_written() {
        let root = image(true, false);
        assert_eq!(ensure(root.path()).unwrap(), Wrote::Conf);
    }

    #[test]
    fn an_image_without_c_utf_8_or_with_a_locale_is_left_alone() {
        let bare = image(false, true);
        assert_eq!(ensure(bare.path()).unwrap(), Wrote::Nothing);
        let chosen = image(true, true);
        std::fs::write(
            chosen.path().join("etc/default/locale"),
            "LANG=de_DE.UTF-8\n",
        )
        .unwrap();
        assert_eq!(ensure(chosen.path()).unwrap(), Wrote::Nothing);
        assert!(!chosen.path().join("etc/locale.conf").exists());
    }

    #[test]
    fn a_dangling_default_link_is_not_a_choice() {
        let root = image(true, true);
        std::os::unix::fs::symlink("../locale.conf", root.path().join("etc/default/locale"))
            .unwrap();
        assert_eq!(ensure(root.path()).unwrap(), Wrote::Conf);
        assert_eq!(
            std::fs::read_to_string(root.path().join("etc/default/locale")).unwrap(),
            "LANG=C.UTF-8\n"
        );
    }
}
