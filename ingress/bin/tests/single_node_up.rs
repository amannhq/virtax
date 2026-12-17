//! A single node's host made ready by `host up`, as root, in a network
//! namespace that stands for the host, with another behind its card for the
//! world outside: a port in the set reaches the ingress node's namespace and
//! is answered from the public address, every other port is the host's, the
//! set follows as ports come and go, a run again keeps it, and `host down`
//! takes it all back. worker/kernel/try/in-stock-vm runs it on each kernel.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use virtax_ingress::single_node::{SingleNode, VETH};
use virtax_network::{SingleNodePorts, Transport};

const PUBLIC: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 10);
const ROUTER: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 1);
const CARD: &str = "vx-card";
const PORT: u16 = 30_000;
const HOSTS_OWN: u16 = 22;
const FAR: u16 = 9_999;
const PATIENCE: Duration = Duration::from_secs(2);

fn run(program: &str, arguments: &[&str]) {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .expect("the command runs");
    assert!(
        output.status.success(),
        "{program} {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Runs `work` on a thread of its own in the named namespace.
fn in_namespace<T: Send + 'static>(name: &str, work: impl FnOnce() -> T + Send + 'static) -> T {
    let path = format!("/run/netns/{name}");
    std::thread::spawn(move || {
        let file = std::fs::File::open(&path).expect("the namespace");
        // SAFETY: setns takes a descriptor that stays open across the call and moves only this thread.
        let moved = unsafe { libc::setns(file.as_raw_fd(), libc::CLONE_NEWNET) };
        assert_eq!(moved, 0, "setns: {}", std::io::Error::last_os_error());
        work()
    })
    .join()
    .expect("the namespace's thread")
}

/// Answers every connection to `at` with `word`, on a thread of its own in
/// the namespace given, or in this thread's when none is.
fn answering(namespace: Option<&str>, at: SocketAddrV4, word: &'static str) {
    let listen = move || {
        let listener = TcpListener::bind(at).expect("a listener");
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                drop(stream.write_all(word.as_bytes()));
            }
        });
    };
    match namespace {
        Some(name) => in_namespace(name, listen),
        None => listen(),
    }
}

/// What a connection to `to` from the namespace given, or from this
/// thread's, answers: None when it is refused or never answered. The host's
/// own connections leave from the public address, the card's.
fn asked(namespace: Option<&str>, to: SocketAddrV4) -> Option<String> {
    let ask = move || {
        let mut stream = TcpStream::connect_timeout(&SocketAddr::V4(to), PATIENCE).ok()?;
        stream.set_read_timeout(Some(PATIENCE)).ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).ok()?;
        Some(answer)
    };
    match namespace {
        Some(name) => in_namespace(name, ask),
        None => ask(),
    }
}

fn reserved() -> String {
    std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_reserved_ports")
        .expect("the reserved ports")
}

#[test]
#[ignore = "needs root: worker/kernel/try/in-stock-vm runs it"]
fn a_single_nodes_host_hands_the_ingress_nodes_ports_across_and_keeps_the_rest() {
    let id = std::process::id();
    let world = format!("vx-world-{id}");
    let namespace = format!("vx-ing-{id}");
    let pins = PathBuf::from(format!("/sys/fs/bpf/virtax-single-node-test-{id}"));
    let (world_for_host, namespace_for_host, pins_for_host) =
        (world.clone(), namespace.clone(), pins.clone());
    std::thread::spawn(move || {
        // SAFETY: unshare touches no memory; CLONE_NEWNET moves only this thread, and what it starts, to a namespace of its own: the host's here.
        let unshared = unsafe { libc::unshare(libc::CLONE_NEWNET) };
        assert_eq!(unshared, 0, "unshare: {}", std::io::Error::last_os_error());
        let (world, namespace, pins) = (world_for_host, namespace_for_host, pins_for_host);
        run("ip", &["link", "set", "lo", "up"]);
        run("ip", &["netns", "add", &world]);
        run("ip", &["link", "add", CARD, "type", "veth", "peer", "name", "wan", "netns", &world]);
        run("ip", &["address", "add", &format!("{PUBLIC}/24"), "dev", CARD]);
        run("ip", &["link", "set", CARD, "up"]);
        run("ip", &["-n", &world, "address", "add", &format!("{ROUTER}/24"), "dev", "wan"]);
        run("ip", &["-n", &world, "link", "set", "wan", "up"]);
        run("ip", &["-n", &world, "link", "set", "lo", "up"]);
        run("ip", &["route", "add", "default", "via", &ROUTER.to_string()]);
        let host = SingleNode {
            namespace: namespace.clone(),
            card: CARD.into(),
            address: PUBLIC,
            worker: Ipv4Addr::new(10, 255, 255, 249),
            ingress: Ipv4Addr::new(10, 255, 255, 250),
            control: Ipv4Addr::new(10, 255, 255, 251),
            prefix: 29,
            public_ports: std::iter::once(PORT..=PORT + 10).collect(),
            pins: pins.clone(),
        };
        let mut wide = host.clone();
        wide.public_ports = std::iter::once(10_000..=65_535).collect();
        let refused = wide.up().expect_err("a range over the host's whole local port range is refused");
        assert!(
            refused.to_string().contains("no port for its own connections"),
            "refused in words: {refused:#}"
        );
        assert!(
            !std::path::Path::new(&format!("/run/netns/{namespace}")).exists(),
            "and nothing is made"
        );
        host.up().expect("the host is made ready");
        assert!(
            reserved().contains(&format!("{PORT}-{}", PORT + 10)),
            "the range's ports are kept from the host's own: {}",
            reserved()
        );
        assert_eq!(
            in_namespace(&namespace, || std::fs::read_to_string("/proc/sys/net/ipv4/ip_forward")
                .expect("the namespace's forwarding")),
            "1\n",
            "the namespace forwards, as the edge's way back needs"
        );
        let public = |port| SocketAddrV4::new(PUBLIC, port);
        answering(Some(&namespace), public(PORT), "ingress");
        answering(None, public(HOSTS_OWN), "host");
        answering(Some(&world), SocketAddrV4::new(ROUTER, FAR), "world");

        assert_eq!(
            asked(Some(&world), public(PORT)),
            None,
            "a port not in the set is not handed across"
        );
        let mut ports = SingleNodePorts::open(&pins).expect("the set");
        ports
            .keep(&[(Transport::Tcp, PORT)])
            .expect("the port given out");
        assert_eq!(
            asked(Some(&world), public(PORT)).as_deref(),
            Some("ingress"),
            "a port given out is answered inside the ingress node's namespace, from the public address"
        );
        assert_eq!(
            asked(Some(&world), public(HOSTS_OWN)).as_deref(),
            Some("host"),
            "the host's own port is the host's"
        );
        assert_eq!(
            asked(None, SocketAddrV4::new(ROUTER, FAR)).as_deref(),
            Some("world"),
            "the host's own connection out from the public address is answered"
        );
        assert_eq!(
            asked(Some(&namespace), SocketAddrV4::new(ROUTER, FAR)).as_deref(),
            Some("world"),
            "the ingress node's own connection out leaves masqueraded"
        );

        host.up().expect("a run again");
        assert_eq!(
            asked(Some(&world), public(PORT)).as_deref(),
            Some("ingress"),
            "a run again keeps the set"
        );

        ports.keep(&[]).expect("the port taken back");
        answering(None, public(PORT), "host again");
        assert_eq!(
            asked(Some(&world), public(PORT)).as_deref(),
            Some("host again"),
            "a port taken back is the host's again"
        );

        host.down().expect("taken back");
        assert!(!std::path::Path::new(&format!("/run/netns/{namespace}")).exists());
        assert!(!pins.exists(), "the host's pins are gone");
        let veth = Command::new("ip").args(["link", "show", "dev", VETH]).output().expect("ip runs");
        assert!(!veth.status.success(), "the veth is gone");
        assert!(
            !reserved().contains(&format!("{PORT}-")),
            "the range's ports are the host's again: {}",
            reserved()
        );
        run("ip", &["netns", "del", &world]);
    })
    .join()
    .expect("the host's thread");
}
