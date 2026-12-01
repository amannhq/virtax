use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::machine::Variables;
use crate::users::User;

pub const STANDARD_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const C_UTF8: &str = "usr/lib/locale/C.utf8";

fn set(variables: &mut Variables, pairs: impl IntoIterator<Item = (&'static str, Vec<u8>)>) {
    variables.extend(
        pairs
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value)),
    );
}

fn home(user: &User) -> Vec<u8> {
    user.home.as_os_str().as_bytes().to_vec()
}

fn runtime_directory(user: &User) -> Vec<u8> {
    format!("/run/user/{}", user.identity.uid).into_bytes()
}

pub fn of_the_command(machine: &Variables, user: &User, host: &str) -> Variables {
    let mut variables = Variables::new();
    set(
        &mut variables,
        [
            ("PATH", STANDARD_PATH.into()),
            ("HOME", home(user)),
            ("TERM", b"xterm".to_vec()),
        ],
    );
    variables.extend(machine.clone());
    set(
        &mut variables,
        [("HOSTNAME", host.into()), ("container", b"docker".to_vec())],
    );
    if user.identity.uid != 0 {
        set(
            &mut variables,
            [("XDG_RUNTIME_DIR", runtime_directory(user))],
        );
    }
    variables
}

fn merged_path(given: Option<&[u8]>) -> Vec<u8> {
    let mut directories: Vec<&[u8]> = given
        .into_iter()
        .flat_map(|given| given.split(|byte| *byte == b':'))
        .filter(|directory| !directory.is_empty())
        .collect();
    for standard in STANDARD_PATH.split(':').map(str::as_bytes) {
        if !directories.contains(&standard) {
            directories.push(standard);
        }
    }
    directories.join(&b':')
}

pub fn of_an_exec(
    machine: &Variables,
    user: &User,
    asked: impl IntoIterator<Item = (String, String)>,
    root: &Path,
) -> Variables {
    let mut variables = Variables::new();
    set(
        &mut variables,
        [
            ("TERM", b"xterm-256color".to_vec()),
            ("HOME", home(user)),
            ("USER", user.name.clone().into_bytes()),
            ("SHELL", b"/bin/bash".to_vec()),
            ("SYSTEMD_IGNORE_CHROOT", b"1".to_vec()),
            ("XDG_RUNTIME_DIR", runtime_directory(user)),
        ],
    );
    variables.extend(machine.clone());
    variables.extend(
        asked
            .into_iter()
            .map(|(name, value)| (name, value.into_bytes())),
    );
    let path = merged_path(variables.get("PATH").map(Vec::as_slice));
    set(&mut variables, [("PATH", path)]);
    if !variables.contains_key("LANG")
        && !variables.contains_key("LC_ALL")
        && root.join(C_UTF8).is_dir()
    {
        set(&mut variables, [("LANG", b"C.UTF-8".to_vec())]);
    }
    variables
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::spawn::Identity;

    fn user(uid: u32, name: &str, home: &str) -> User {
        User {
            name: name.to_owned(),
            identity: Identity {
                uid,
                gid: uid,
                groups: Vec::new(),
            },
            home: PathBuf::from(home),
        }
    }

    fn variables(pairs: &[(&str, &str)]) -> Variables {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn the_command_is_told_it_runs_in_a_container_as_takeoff_tells_it() {
        let root = user(0, "root", "/root");
        assert_eq!(
            of_the_command(&Variables::new(), &root, "web-1"),
            variables(&[
                (
                    "PATH",
                    "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
                ),
                ("HOME", "/root"),
                ("TERM", "xterm"),
                ("HOSTNAME", "web-1"),
                ("container", "docker"),
            ])
        );
    }

    #[test]
    fn the_machine_sets_its_own_but_not_the_container_or_the_host_name() {
        let machine = variables(&[
            ("PATH", "/opt/bin"),
            ("TERM", "dumb"),
            ("container", "podman"),
            ("HOSTNAME", "other"),
        ]);
        let set = of_the_command(&machine, &user(1000, "ada", "/home/ada"), "web-1");
        assert_eq!(set["PATH"], b"/opt/bin");
        assert_eq!(set["TERM"], b"dumb");
        assert_eq!(set["container"], b"docker");
        assert_eq!(set["HOSTNAME"], b"web-1");
        assert_eq!(set["HOME"], b"/home/ada");
        assert_eq!(set["XDG_RUNTIME_DIR"], b"/run/user/1000");
        assert!(!set.contains_key("USER"));
    }

    #[test]
    fn an_exec_gets_what_takeoff_gives_a_command_run_inside() {
        let nowhere = tempfile::tempdir().unwrap();
        let set = of_an_exec(
            &Variables::new(),
            &user(1000, "ada", "/home/ada"),
            [],
            nowhere.path(),
        );
        assert_eq!(
            set,
            variables(&[
                (
                    "PATH",
                    "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
                ),
                ("HOME", "/home/ada"),
                ("USER", "ada"),
                ("TERM", "xterm-256color"),
                ("SHELL", "/bin/bash"),
                ("SYSTEMD_IGNORE_CHROOT", "1"),
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ])
        );
    }

    #[test]
    fn a_path_given_to_an_exec_keeps_the_standard_directories_after_it() {
        let nowhere = tempfile::tempdir().unwrap();
        let set = of_an_exec(
            &variables(&[("PATH", "/opt/bin:/usr/bin")]),
            &user(0, "root", "/root"),
            [("GREETING".to_owned(), "hello".to_owned())],
            nowhere.path(),
        );
        assert_eq!(
            set["PATH"],
            b"/opt/bin:/usr/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/sbin:/bin"
        );
        assert_eq!(set["GREETING"], b"hello");
    }

    #[test]
    fn an_exec_speaks_utf_8_when_the_image_can_and_nothing_chose_otherwise() {
        let image = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(image.path().join(C_UTF8)).unwrap();
        let root = user(0, "root", "/root");
        let set = of_an_exec(&Variables::new(), &root, [], image.path());
        assert_eq!(set["LANG"], b"C.UTF-8");
        let chosen = of_an_exec(
            &variables(&[("LC_ALL", "de_DE.UTF-8")]),
            &root,
            [],
            image.path(),
        );
        assert!(!chosen.contains_key("LANG"));
    }
}
