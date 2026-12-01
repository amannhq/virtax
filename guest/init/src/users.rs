use std::path::{Path, PathBuf};

use crate::spawn::Identity;

pub struct User {
    pub name: String,
    pub identity: Identity,
    pub home: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub struct NoSuchUser(pub String);

struct Account {
    name: String,
    uid: u32,
    gid: u32,
    home: PathBuf,
}

struct Group {
    name: String,
    gid: u32,
    members: Vec<String>,
}

fn accounts(passwd: &str) -> Vec<Account> {
    passwd
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let _password = fields.next()?;
            let uid = fields.next()?.parse().ok()?;
            let gid = fields.next()?.parse().ok()?;
            let _gecos = fields.next()?;
            let home = fields.next()?;
            Some(Account {
                name: name.to_owned(),
                uid,
                gid,
                home: PathBuf::from(home),
            })
        })
        .collect()
}

fn groups(group: &str) -> Vec<Group> {
    group
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let _password = fields.next()?;
            let gid = fields.next()?.parse().ok()?;
            let members = fields
                .next()
                .unwrap_or_default()
                .split(',')
                .filter(|member| !member.is_empty())
                .map(str::to_owned)
                .collect();
            Some(Group {
                name: name.to_owned(),
                gid,
                members,
            })
        })
        .collect()
}

pub fn find(root: &Path, user: Option<&str>) -> Result<User, NoSuchUser> {
    let passwd = std::fs::read_to_string(root.join("etc/passwd")).unwrap_or_default();
    let group = std::fs::read_to_string(root.join("etc/group")).unwrap_or_default();
    resolve(&passwd, &group, user)
}

pub fn resolve(passwd: &str, group: &str, user: Option<&str>) -> Result<User, NoSuchUser> {
    let accounts = accounts(passwd);
    let groups = groups(group);
    let asked = user.unwrap_or("root");
    let missing = || NoSuchUser(asked.to_owned());
    let (who, group_asked) = match asked.split_once(':') {
        Some((who, group)) => (who, Some(group)),
        None => (asked, None),
    };
    let account = accounts
        .iter()
        .find(|account| account.name == who)
        .or_else(|| {
            let uid = who.parse::<u32>().ok()?;
            accounts.iter().find(|account| account.uid == uid)
        });
    let (name, uid, gid, home) = match (account, who.parse::<u32>()) {
        (Some(account), _) => (
            account.name.clone(),
            account.uid,
            account.gid,
            account.home.clone(),
        ),
        (None, Ok(0)) => ("root".to_owned(), 0, 0, PathBuf::from("/root")),
        (None, Ok(uid)) => (uid.to_string(), uid, 0, PathBuf::from("/")),
        (None, Err(_)) => return Err(missing()),
    };
    let gid = match group_asked {
        None => gid,
        Some(asked) => groups
            .iter()
            .find(|group| group.name == asked)
            .map(|group| group.gid)
            .or_else(|| asked.parse().ok())
            .ok_or_else(missing)?,
    };
    let mut supplementary: Vec<u32> = groups
        .iter()
        .filter(|group| group.members.contains(&name))
        .map(|group| group.gid)
        .collect();
    if !supplementary.contains(&gid) {
        supplementary.insert(0, gid);
    }
    Ok(User {
        name,
        identity: Identity {
            uid,
            gid,
            groups: supplementary,
        },
        home,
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
        assert_eq!(user.identity.groups, vec![1000, 998]);
        assert_eq!(user.home, PathBuf::from("/home/ada"));
    }

    #[test]
    fn a_number_and_a_group_are_taken_as_given() {
        let user = resolve(PASSWD, GROUP, Some("4242:docker")).unwrap();
        assert_eq!((user.identity.uid, user.identity.gid), (4242, 998));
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
