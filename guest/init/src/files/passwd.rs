use std::fs::File;
use std::io::Read;
use std::os::fd::BorrowedFd;

use nix::errno::Errno;
use nix::fcntl::OFlag;
use nix::sys::stat::fstat;

use super::failure::{At, Failure};
use super::user::User;
use super::walk::{Type, open};

const PASSWD: &[u8] = b"/etc/passwd";
const GROUP: &[u8] = b"/etc/group";
const LARGEST: u64 = 64 << 20;

pub(crate) fn named(root: BorrowedFd<'_>, name: &str) -> Result<User, Failure> {
    let no_such_user = || Failure::NoSuchUser(name.to_owned());
    let wanted = name.as_bytes();
    if wanted.is_empty() {
        return Err(no_such_user());
    }
    let users = table(root, PASSWD)?;
    let (uid, gid, home) = lines(&users)
        .find_map(|fields| account(&fields, wanted))
        .ok_or_else(no_such_user)?;
    let groups = table(root, GROUP)?;
    let mut member: Vec<u32> = lines(&groups)
        .filter_map(|fields| membership(&fields, wanted))
        .chain([gid])
        .collect();
    member.sort_unstable();
    member.dedup();
    Ok(User {
        uid,
        gid,
        groups: member,
        home,
    })
}

fn table(root: BorrowedFd<'_>, path: &[u8]) -> Result<Vec<u8>, Failure> {
    let opened = match open(
        root,
        path,
        OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOCTTY,
    ) {
        Ok(opened) => opened,
        Err(Errno::ENOENT | Errno::ENOTDIR) => return Ok(Vec::new()),
        Err(errno) => return Err(errno).at(path),
    };
    if Type::of(&fstat(&opened).at(path)?) != Type::File {
        return Ok(Vec::new());
    }
    let mut bytes = Vec::new();
    File::from(opened)
        .take(LARGEST)
        .read_to_end(&mut bytes)
        .at(path)?;
    Ok(bytes)
}

fn lines(table: &[u8]) -> impl Iterator<Item = Vec<&[u8]>> {
    table
        .split(|byte| *byte == b'\n')
        .map(|line| line.split(|byte| *byte == b':').collect())
}

fn account(fields: &[&[u8]], wanted: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let [name, _password, uid, gid, _about, home, ..] = fields else {
        return None;
    };
    if *name != wanted {
        return None;
    }
    let home = match home.first() {
        Some(b'/') => home.to_vec(),
        _ => b"/".to_vec(),
    };
    Some((number(uid)?, number(gid)?, home))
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
