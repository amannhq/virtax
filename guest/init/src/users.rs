use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use crate::files;
use crate::spawn::Identity;

pub struct User {
    pub name: String,
    pub identity: Identity,
    pub home: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub struct NoSuchUser(pub String);

pub fn find(root: &Path, user: Option<&str>) -> Result<User, NoSuchUser> {
    let passwd = std::fs::read_to_string(root.join("etc/passwd")).unwrap_or_default();
    let group = std::fs::read_to_string(root.join("etc/group")).unwrap_or_default();
    resolve(&passwd, &group, user)
}

pub fn resolve(passwd: &str, group: &str, user: Option<&str>) -> Result<User, NoSuchUser> {
    let written = user.unwrap_or("0");
    let user =
        files::from_tables(passwd.as_bytes(), group.as_bytes(), written).map_err(NoSuchUser)?;
    Ok(User {
        name: user.name,
        identity: Identity {
            uid: user.uid,
            gid: user.gid,
            groups: user.groups,
        },
        home: PathBuf::from(OsString::from_vec(user.home)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWD: &str = "root:x:0:0:root:/root:/bin/bash\nada:x:1000:1000::/home/ada:/bin/sh\n";
    const GROUP: &str = "root:x:0:\nada:x:1000:\ndocker:x:998:ada\n";

    #[test]
    fn no_user_is_root() {
        let user = resolve(PASSWD, GROUP, None).unwrap();
        assert_eq!((user.identity.uid, user.identity.gid), (0, 0));
        assert_eq!(user.home, PathBuf::from("/root"));
    }

    #[test]
    fn a_name_takes_its_ids_home_and_groups() {
        let user = resolve(PASSWD, GROUP, Some("ada")).unwrap();
        assert_eq!((user.identity.uid, user.identity.gid), (1000, 1000));
        assert_eq!(user.identity.groups, vec![998, 1000]);
        assert_eq!(user.home, PathBuf::from("/home/ada"));
    }

    #[test]
    fn a_number_and_a_group_are_taken_as_given() {
        let user = resolve(PASSWD, GROUP, Some("4242:docker")).unwrap();
        assert_eq!((user.identity.uid, user.identity.gid), (4242, 998));
    }

    #[test]
    fn a_number_the_machine_lacks_is_its_own_group_with_home_at_the_root() {
        let user = resolve(PASSWD, GROUP, Some("4242")).unwrap();
        assert_eq!((user.identity.uid, user.identity.gid), (4242, 4242));
        assert_eq!(user.identity.groups, vec![4242]);
        assert_eq!(user.home, PathBuf::from("/"));
        assert_eq!(user.name, "4242");
        let user = resolve("", "", None).unwrap();
        assert_eq!((user.identity.uid, user.home), (0, PathBuf::from("/")));
    }

    #[test]
    fn an_unknown_name_is_no_such_user() {
        assert_eq!(
            resolve(PASSWD, GROUP, Some("bob")).err(),
            Some(NoSuchUser("bob".into()))
        );
        assert_eq!(
            resolve(PASSWD, GROUP, Some("ada:nobody")).err(),
            Some(NoSuchUser("ada:nobody".into()))
        );
    }
}
