use std::fs::File;
use std::io::Read;
use std::os::fd::BorrowedFd;

use nix::errno::Errno;
use nix::fcntl::OFlag;
use nix::sys::stat::fstat;

use super::user::User;
use super::walk::{Type, open};

const PASSWD: &str = "/etc/passwd";
const GROUP: &str = "/etc/group";
const LARGEST: u64 = 64 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unresolved {
    NoSuchUser(String),
    Unreadable { path: &'static str, errno: Errno },
}

pub(crate) fn resolve(root: BorrowedFd<'_>, written: &str) -> Result<User, Unresolved> {
    let users = table(root, PASSWD)?;
    let groups = table(root, GROUP)?;
    from_tables(&users, &groups, written).map_err(Unresolved::NoSuchUser)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Id<'a> {
    Number(u32),
    Name(&'a [u8]),
}

fn id(written: &str) -> Option<Id<'_>> {
    match written.as_bytes() {
        [] => None,
        digits if digits.iter().all(u8::is_ascii_digit) => match written.parse() {
            Ok(u32::MAX) | Err(_) => None,
            Ok(number) => Some(Id::Number(number)),
        },
        name => Some(Id::Name(name)),
    }
}

struct Account {
    name: Option<Vec<u8>>,
    uid: u32,
    gid: u32,
    home: Vec<u8>,
}

pub(crate) fn from_tables(users: &[u8], groups: &[u8], written: &str) -> Result<User, String> {
    let no_such_user = || written.to_owned();
    let (who, group) = match written.split_once(':') {
        Some((who, group)) => (who, Some(group)),
        None => (written, None),
    };
    let account = match id(who).ok_or_else(no_such_user)? {
        Id::Number(uid) => lines(users)
            .find_map(|fields| account(&fields, Id::Number(uid)))
            .unwrap_or(Account {
                name: None,
                uid,
                gid: uid,
                home: b"/".to_vec(),
            }),
        Id::Name(name) => lines(users)
            .find_map(|fields| account(&fields, Id::Name(name)))
            .ok_or_else(no_such_user)?,
    };
    let gid = match group.map(id) {
        None => account.gid,
        Some(None) => return Err(no_such_user()),
        Some(Some(Id::Number(gid))) => gid,
        Some(Some(Id::Name(name))) => lines(groups)
            .find_map(|fields| group_named(&fields, name))
            .ok_or_else(no_such_user)?,
    };
    let mut member: Vec<u32> = match &account.name {
        Some(name) => lines(groups)
            .filter_map(|fields| membership(&fields, name))
            .collect(),
        None => Vec::new(),
    };
    member.push(gid);
    member.sort_unstable();
    member.dedup();
    Ok(User {
        name: account.name.map_or_else(
            || who.to_owned(),
            |name| String::from_utf8_lossy(&name).into_owned(),
        ),
        uid: account.uid,
        gid,
        groups: member,
        home: account.home,
    })
}

fn table(root: BorrowedFd<'_>, path: &'static str) -> Result<Vec<u8>, Unresolved> {
    let unreadable = |errno| Unresolved::Unreadable { path, errno };
    let opened = match open(
        root,
        path.as_bytes(),
        OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOCTTY,
    ) {
        Ok(opened) => opened,
        Err(Errno::ENOENT | Errno::ENOTDIR) => return Ok(Vec::new()),
        Err(errno) => return Err(unreadable(errno)),
    };
    if Type::of(&fstat(&opened).map_err(unreadable)?) != Type::File {
        return Ok(Vec::new());
    }
    let mut bytes = Vec::new();
    File::from(opened)
        .take(LARGEST)
        .read_to_end(&mut bytes)
        .map_err(|error| unreadable(error.raw_os_error().map_or(Errno::EIO, Errno::from_raw)))?;
    Ok(bytes)
}

fn lines(table: &[u8]) -> impl Iterator<Item = Vec<&[u8]>> {
    table
        .split(|byte| *byte == b'\n')
        .map(|line| line.split(|byte| *byte == b':').collect())
}

fn account(fields: &[&[u8]], wanted: Id<'_>) -> Option<Account> {
    let [name, _password, uid, gid, _about, home, ..] = fields else {
        return None;
    };
    let uid = number(uid)?;
    let found = match wanted {
        Id::Name(wanted) => *name == wanted,
        Id::Number(wanted) => uid == wanted,
    };
    if !found || name.is_empty() {
        return None;
    }
    let home = match home.first() {
        Some(b'/') => home.to_vec(),
        _ => b"/".to_vec(),
    };
    Some(Account {
        name: Some(name.to_vec()),
        uid,
        gid: number(gid)?,
        home,
    })
}

fn group_named(fields: &[&[u8]], wanted: &[u8]) -> Option<u32> {
    let [name, _password, gid, ..] = fields else {
        return None;
    };
    (*name == wanted).then_some(*gid).and_then(number)
}

fn membership(fields: &[&[u8]], wanted: &[u8]) -> Option<u32> {
    let [_name, _password, gid, members, ..] = fields else {
        return None;
    };
    let listed = members
        .split(|byte| *byte == b',')
        .any(|member| member == wanted);
    listed.then_some(*gid).and_then(number)
}

fn number(field: &[u8]) -> Option<u32> {
    std::str::from_utf8(field).ok()?.parse().ok()
}
