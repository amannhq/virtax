use std::io;
use std::path::Path;

const LONGEST: usize = 63;

fn can_be(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= LONGEST
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

pub fn chosen<'a>(name: Option<&'a str>, id: &'a str) -> &'a str {
    name.filter(|name| can_be(name)).unwrap_or(id)
}

pub fn set(name: &str) -> io::Result<()> {
    // SAFETY: the pointer and the length describe the bytes of the name.
    match unsafe { libc::sethostname(name.as_ptr().cast(), name.len()) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn whole(name: &str) -> String {
    format!("127.0.0.1 localhost\n::1 localhost\n127.0.0.1 {name}\n")
}

fn renamed(hosts: &str, name: &str) -> String {
    let mut out = String::with_capacity(hosts.len() + name.len() + 16);
    let mut bound = false;
    for line in hosts.lines() {
        let mut fields = line.split_whitespace();
        let loopback = fields.next() == Some("127.0.0.1");
        let local = fields
            .next()
            .is_some_and(|first| first == "localhost" || first.starts_with("localhost."));
        if loopback && !local {
            out.push_str(&format!("127.0.0.1 {name}\n"));
            bound = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !bound {
        out.push_str(&format!("127.0.0.1 {name}\n"));
    }
    out
}

fn replace(path: &Path, text: &str) -> io::Result<()> {
    let mut staged = path.as_os_str().to_owned();
    staged.push(".virtax");
    std::fs::write(&staged, text)?;
    std::fs::rename(&staged, path)
}

pub fn write(root: &Path, name: &str, before: Option<&str>) -> io::Result<()> {
    let etc = root.join("etc");
    let hosts = etc.join("hosts");
    let text = match before {
        None => whole(name),
        Some(before) if before == name => return Ok(()),
        Some(_) => renamed(&std::fs::read_to_string(&hosts).unwrap_or_default(), name),
    };
    std::fs::create_dir_all(&etc)?;
    replace(&etc.join("hostname"), &format!("{name}\n"))?;
    replace(&hosts, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_that_boots_gets_takeoffs_hosts_and_its_name() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("etc")).unwrap();
        std::fs::write(root.path().join("etc/hosts"), "10.0.0.9 elsewhere\n").unwrap();
        write(root.path(), "web-1", None).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.path().join("etc/hosts")).unwrap(),
            "127.0.0.1 localhost\n::1 localhost\n127.0.0.1 web-1\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("etc/hostname")).unwrap(),
            "web-1\n"
        );
    }

    #[test]
    fn a_machine_renamed_while_it_runs_keeps_its_hosts_but_the_name() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("etc")).unwrap();
        std::fs::write(
            root.path().join("etc/hosts"),
            "127.0.0.1 localhost\n127.0.0.1 web-1\n10.0.0.9 db\n",
        )
        .unwrap();
        write(root.path(), "web-2", Some("web-1")).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.path().join("etc/hosts")).unwrap(),
            "127.0.0.1 localhost\n127.0.0.1 web-2\n10.0.0.9 db\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("etc/hostname")).unwrap(),
            "web-2\n"
        );
    }

    #[test]
    fn a_begin_with_the_same_name_leaves_the_files_alone() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("etc")).unwrap();
        std::fs::write(root.path().join("etc/hosts"), "127.0.0.1 mine\n").unwrap();
        write(root.path(), "web-1", Some("web-1")).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.path().join("etc/hosts")).unwrap(),
            "127.0.0.1 mine\n"
        );
        assert!(!root.path().join("etc/hostname").exists());
    }

    #[test]
    fn a_hosts_without_a_name_gets_one() {
        assert_eq!(
            renamed("127.0.0.1 localhost\n", "web-1"),
            "127.0.0.1 localhost\n127.0.0.1 web-1\n"
        );
    }

    #[test]
    fn a_name_that_can_be_a_host_name_is_the_host_name() {
        assert_eq!(chosen(Some("web-1"), "m-123"), "web-1");
        assert_eq!(chosen(Some(&"a".repeat(63)), "m-123"), "a".repeat(63));
    }

    #[test]
    fn otherwise_the_id_is() {
        assert_eq!(chosen(None, "m-123"), "m-123");
        assert_eq!(chosen(Some(""), "m-123"), "m-123");
        assert_eq!(chosen(Some("my web"), "m-123"), "m-123");
        assert_eq!(chosen(Some("web.example"), "m-123"), "m-123");
        assert_eq!(chosen(Some("café"), "m-123"), "m-123");
        assert_eq!(chosen(Some(&"a".repeat(64)), "m-123"), "m-123");
    }
}
