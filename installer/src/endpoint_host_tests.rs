//! A host brought to what its endpoint in a fabric needs, for real, in a
//! network namespace shaped as the first fabric's hosts are: a bond of two
//! ports that carries the node's address and its default route, and two
//! further ports as the links, each cabled to a switch's side in a namespace
//! of its own. What install-node.sh refuses, what it brings the host to, what
//! it leaves alone, what the host's own start brings back without it, and
//! that nothing of the bond changes.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

const INSTALL_NODE: &str = include_str!("../node/install-node.sh");
const AT: &str = "10.0.0.21";
const ENDPOINT: &str = "10.255.0.21";
const FAR: &str = "10.255.0.99";

/// install-node.sh's own function `name`, as it stands in the script.
fn function(name: &str) -> &'static str {
    let start = INSTALL_NODE
        .find(&format!("\n{name}() {{"))
        .unwrap_or_else(|| panic!("install-node.sh has no {name}"))
        + 1;
    let end = start + INSTALL_NODE[start..].find("\n}\n").expect("its end") + 3;
    &INSTALL_NODE[start..end]
}

fn endpoint_functions() -> String {
    [
        "say",
        "put_whole",
        "put_text",
        "endpoint_reached",
        "endpoint_refused",
        "endpoint_carried",
        "endpoint_settings",
        "endpoint_take_in",
        "endpoint_sysctl",
        "endpoint_up",
        "endpoint_differs",
        "endpoint_unit",
        "endpoint_program",
        "ensure_endpoint",
    ]
    .iter()
    .map(|name| function(name))
    .collect()
}

fn run(script: &str) -> Output {
    Command::new("bash")
        .args(["-c", script])
        .output()
        .expect("bash runs")
}

fn sh(script: &str) -> String {
    let output = run(&format!("set -e\n{script}"));
    assert!(
        output.status.success(),
        "{script}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The host and the switch's side of its cards, each a namespace, taken away
/// when dropped.
struct Host {
    host: String,
    switch: String,
}

impl Drop for Host {
    fn drop(&mut self) {
        for name in [&self.host, &self.switch] {
            drop(Command::new("ip").args(["netns", "delete", name]).status());
        }
    }
}

impl Host {
    /// bond0 of p0 and p1, active-backup, with the node's address, a default
    /// route and 9000 bytes; ens-a and ens-b as they come, down and 1500
    /// bytes; and the switch's side of all four. The host's own check of a
    /// packet's way back is on for every card, strict, as a host may have it.
    fn new(test: &str) -> Self {
        let host = Self {
            host: format!("vxh-{}-{test}", std::process::id()),
            switch: format!("vxs-{}-{test}", std::process::id()),
        };
        let (h, s) = (&host.host, &host.switch);
        sh(&format!(
            r#"
ip netns add {h}
ip netns add {s}
ip -n {s} link set lo up
ip -n {h} link set lo up
ip netns exec {h} sh -c 'echo 1 > /proc/sys/net/ipv4/conf/all/rp_filter; echo 1 > /proc/sys/net/ipv4/conf/default/rp_filter'
ip netns exec {s} sh -c 'echo 0 > /proc/sys/net/ipv4/conf/all/rp_filter; echo 0 > /proc/sys/net/ipv4/conf/default/rp_filter'
ip -n {h} link add bond0 type bond mode active-backup miimon 100
for port in p0 p1; do
    ip -n {h} link add $port type veth peer name s$port netns {s}
    ip -n {s} link set s$port mtu 9000 up
    ip -n {h} link set $port mtu 9000
    ip -n {h} link set $port master bond0
done
ip -n {h} link set bond0 mtu 9000 up
ip -n {h} addr add {AT}/24 dev bond0
ip -n {h} route add default via 10.0.0.1 dev bond0
ip -n {s} link add sbond type bond mode active-backup miimon 100
for port in sp0 sp1; do ip -n {s} link set $port down; ip -n {s} link set $port master sbond; done
ip -n {s} link set sbond mtu 9000 up
ip -n {s} addr add 10.0.0.1/24 dev sbond
for link in a b; do
    ip -n {h} link add ens-$link type veth peer name s$link netns {s}
    ip -n {s} link set s$link mtu 9000 up
done
ip -n {s} addr add {FAR}/32 dev lo
for card in sp0 sp1 sa sb; do ip netns exec {s} sh -c "echo 0 > /proc/sys/net/ipv4/conf/$card/rp_filter"; done
"#
        ));
        host
    }

    fn inside(&self, script: &str) -> String {
        sh(&format!(
            "ip netns exec {} bash -c {}",
            self.host,
            quote(script)
        ))
    }

    fn run_inside(&self, script: &str) -> Output {
        run(&format!(
            "ip netns exec {} bash -c {}",
            self.host,
            quote(script)
        ))
    }

    /// Everything of the host's own network that is not the endpoint's: the
    /// bond and its ports as the kernel has them, its addresses, the bond's
    /// own state, and the IPv4 routes of the host's main table.
    fn bond(&self) -> String {
        self.inside(
            "{ ip -d -o link show dev bond0; ip -d -o link show dev p0; ip -d -o link show dev p1; \
             ip -o addr show dev bond0; ip route show table main; \
             grep -v 'Failure Count' /proc/net/bonding/bond0; \
             all=$(cat /proc/sys/net/ipv4/conf/all/rp_filter); \
             for card in lo bond0 p0 p1 default; do \
                 own=$(cat /proc/sys/net/ipv4/conf/$card/rp_filter); \
                 echo \"$card checks the way back: $(( own > all ? own : all ))\"; \
             done; } | sed 's/[a-z_]*_timer *[0-9.]*//g'",
        )
    }

    fn settled(&self, link: &str, path: &str) -> String {
        self.inside(&format!("cat /proc/sys/net/{path}"))
            .trim()
            .replace("LINK", link)
    }
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// What install-node.sh runs for an endpoint, with the files that bring the
/// host back under `root`, and a systemctl that only writes down what it is
/// asked and enables as systemctl would.
fn installing(root: &Path) -> String {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("a directory");
    crate::stubs::executable(
        &bin.join("systemctl"),
        &format!(
            "#!/bin/sh\necho \"$*\" >> {root}/systemctl.log\ncase \"$1\" in enable) mkdir -p {root}/etc/systemd/system/multi-user.target.wants && ln -sf ../virtax-endpoint.service {root}/etc/systemd/system/multi-user.target.wants/virtax-endpoint.service ;; esac\n",
            root = root.display()
        ),
    );
    crate::stubs::executable(
        &bin.join("ip"),
        &format!(
            "#!/bin/sh\ncase \" $* \" in *\" add \"*|*\" del \"*|*\" set \"*) echo \"ip $*\" >> {root}/changes.log ;; esac\nexec /usr/sbin/ip \"$@\"\n",
            root = root.display()
        ),
    );
    std::fs::create_dir_all(root.join("etc/virtax")).expect("a directory");
    std::fs::create_dir_all(root.join("etc/NetworkManager")).expect("a directory");
    std::fs::write(
        root.join("etc/virtax/endpoint.env"),
        format!("VIRTAX_ENDPOINT={ENDPOINT}\nVIRTAX_LINKS='ens-a ens-b'\nVIRTAX_NODE_AT={AT}\n"),
    )
    .expect("the endpoint file");
    format!(
        "set -euo pipefail\nexport PATH={bin}:$PATH\nrole=worker\nendpoint_root={root}\n{functions}",
        bin = bin.display(),
        root = root.display(),
        functions = endpoint_functions(),
    )
}

fn changes(root: &Path) -> String {
    std::fs::read_to_string(root.join("changes.log")).unwrap_or_default()
}

#[test]
#[ignore = "needs CAP_NET_ADMIN: ./check runs it with sudo"]
fn as_root_a_link_in_use_is_refused_and_the_host_is_left_as_it_was() {
    let host = Host::new("refused");
    let bond = host.bond();
    let refused = |links: &str, ssh: &str| {
        host.inside(&format!(
            "{ssh}{}{}endpoint_refused {AT} {links}",
            function("endpoint_reached"),
            function("endpoint_refused")
        ))
    };
    assert_eq!(
        refused("p0 nope", ""),
        "the host has no card named nope (link-not-there)\n",
        "a card the host lacks is said first, whichever link it is of"
    );
    let in_use = "is a member of a bond or of a bridge, or carries the address the node is reached at: it cannot be a link of its own to the fabric (link-in-use)\n";
    assert_eq!(refused("ens-a p0", ""), format!("the card p0 {in_use}"));
    assert_eq!(refused("bond0", ""), format!("the card bond0 {in_use}"));
    host.inside("ip link add br0 type bridge; ip link set ens-b master br0");
    assert_eq!(
        refused("ens-a ens-b", ""),
        format!("the card ens-b {in_use}")
    );
    host.inside("ip link set ens-b nomaster; ip link del br0; ip addr add 10.9.9.2/24 dev ens-b");
    assert_eq!(
        refused(
            "ens-a ens-b",
            "export SSH_CONNECTION='10.9.9.1 50000 10.9.9.2 22'\n"
        ),
        "the card ens-b is the one the installer reaches the host through: a link in use is never taken for the fabric\n"
    );
    assert_eq!(
        refused(
            "ens-a ens-b",
            "export SSH_CONNECTION='10.0.0.1 50000 10.0.0.21 22'\n"
        ),
        "the card ens-b carries addresses of the host's own (10.9.9.2/24): a link in use for something else is refused, not freed\n"
    );
    let root = TempDir::new().expect("a directory");
    let output = host.run_inside(&format!("{}\nensure_endpoint", installing(root.path())));
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(
            "nothing of its network is changed: the card ens-b carries addresses of the host's own"
        ),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        changes(root.path()),
        "",
        "nothing is changed for a refused link"
    );
    host.inside("ip addr del 10.9.9.2/24 dev ens-b");
    assert_eq!(
        refused(
            "ens-a ens-b",
            "export SSH_CONNECTION='10.0.0.1 50000 10.0.0.21 22'\n"
        ),
        ""
    );
    assert_eq!(host.bond(), bond, "nothing of the bond changed");
}

#[test]
#[ignore = "needs CAP_NET_ADMIN: ./check runs it with sudo"]
fn as_root_the_host_is_brought_to_its_endpoint_left_alone_once_so_and_its_bond_untouched() {
    let host = Host::new("brought");
    let bond = host.bond();
    let root = TempDir::new().expect("a directory");
    let script = installing(root.path());
    host.inside(&format!("{script}\nensure_endpoint"));

    assert_eq!(
        host.inside("ip -o -4 addr show | awk '{print $2, $4}' | grep -v ' 127.0.0.1/8'"),
        format!("lo {ENDPOINT}/32\nbond0 {AT}/24\n"),
        "the endpoint address is the host's own, on its loopback device, which is no card, and no link has an IPv4 address"
    );
    assert_eq!(
        host.inside("ip -o -4 addr show label lo:virtax | awk '{print $4}'"),
        format!("{ENDPOINT}/32\n")
    );
    for link in ["ens-a", "ens-b"] {
        assert!(
            host.inside(&format!("ip link show {link}")).contains(",UP"),
            "{link} is up"
        );
        assert_eq!(
            host.inside(&format!("cat /sys/class/net/{link}/mtu")),
            "9000\n",
            "{link} carries what the links between hosts carry"
        );
        assert_eq!(
            host.inside(&format!(
                "ip -o addr show dev {link} | awk '{{print $3, $NF}}' | sort -u"
            )),
            "inet6 forever\n",
            "{link} has its link's own IPv6 address and nothing else"
        );
        for (path, value) in [
            ("ipv6/conf/LINK/accept_ra", "0"),
            ("ipv6/conf/LINK/autoconf", "0"),
            ("ipv6/conf/LINK/accept_redirects", "0"),
            ("ipv4/conf/LINK/accept_redirects", "0"),
            ("ipv4/conf/LINK/rp_filter", "0"),
            ("ipv4/conf/LINK/ignore_routes_with_linkdown", "1"),
            ("ipv6/conf/LINK/ignore_routes_with_linkdown", "1"),
        ] {
            assert_eq!(
                host.settled(link, &path.replace("LINK", link)),
                value,
                "{path} on {link}"
            );
        }
    }
    assert_eq!(host.settled("", "ipv4/fib_multipath_hash_policy"), "1");
    assert_eq!(
        host.settled("", "ipv4/conf/all/rp_filter"),
        "0",
        "the links' own check is off only with the check for every card off too"
    );
    let sysctl = std::fs::read_to_string(root.path().join("etc/sysctl.d/60-virtax-endpoint.conf"))
        .expect("the settings are kept for each start");
    assert!(
        sysctl.contains("net/ipv6/conf/ens-a/accept_ra = 0\n"),
        "{sysctl}"
    );
    assert!(
        sysctl.contains("net/ipv4/fib_multipath_hash_policy = 1\n"),
        "{sysctl}"
    );
    let unit = std::fs::read_to_string(
        root.path()
            .join("etc/systemd/system/virtax-endpoint.service"),
    )
    .expect("the unit");
    assert!(unit.contains("Requires=sys-subsystem-net-devices-ens\\x2da.device sys-subsystem-net-devices-ens\\x2db.device\n"), "{unit}");
    assert!(unit.contains("Before=network-pre.target virtax-speaker.service virtax-worker.service shutdown.target\n"), "{unit}");
    assert!(
        unit.contains("Environment=VIRTAX_LINK_MTU=9000\n"),
        "{unit}"
    );
    assert_eq!(
        std::fs::read_to_string(
            root.path()
                .join("etc/systemd/network/05-virtax-endpoint-ens-a.network")
        )
        .expect("networkd is told"),
        "[Match]\nName=ens-a\n\n[Link]\nUnmanaged=yes\n"
    );
    assert_eq!(
        std::fs::read_to_string(
            root.path()
                .join("etc/NetworkManager/conf.d/virtax-endpoint.conf")
        )
        .expect("NetworkManager is told"),
        "[keyfile]\nunmanaged-devices=interface-name:ens-a;interface-name:ens-b\n"
    );
    let differs = format!(
        "{}{}{}endpoint_differs {} {AT} {ENDPOINT} ens-a ens-b",
        function("endpoint_carried"),
        function("endpoint_settings"),
        function("endpoint_differs"),
        root.path().display()
    );
    assert_eq!(
        host.inside(&differs),
        "",
        "the probe finds the host as its endpoint needs"
    );
    assert_eq!(host.bond(), bond, "nothing of the bond changed");

    std::fs::remove_file(root.path().join("changes.log")).expect("the first run changed the host");
    std::fs::remove_file(root.path().join("systemctl.log")).expect("the first run asked systemd");
    host.inside(&format!("{script}\nensure_endpoint"));
    assert_eq!(
        changes(root.path()),
        "",
        "a host that already is so is left alone"
    );
    let asked = std::fs::read_to_string(root.path().join("systemctl.log")).expect("systemd asked");
    assert!(!asked.contains("daemon-reload"), "{asked}");

    host.inside("ip link set ens-b down; ip addr add 10.255.0.22/32 dev lo label lo:virtax; sysctl -q -w net.ipv4.fib_multipath_hash_policy=0");
    assert_eq!(
        host.inside(&differs),
        "the endpoint address\nthe link ens-b\nhow the host sends through its links\n",
        "the probe says what is not so"
    );
    host.inside(&format!("{script}\nensure_endpoint"));
    assert_eq!(host.inside(&differs), "");
    assert_eq!(host.bond(), bond, "nothing of the bond changed");
}

#[test]
#[ignore = "needs CAP_NET_ADMIN: ./check runs it with sudo"]
fn as_root_the_host_s_own_start_brings_the_endpoint_back_without_the_installer() {
    let root = TempDir::new().expect("a directory");
    {
        let host = Host::new("first");
        host.inside(&format!("{}\nensure_endpoint", installing(root.path())));
    }
    let host = Host::new("again");
    let bond = host.bond();
    let unit = std::fs::read_to_string(
        root.path()
            .join("etc/systemd/system/virtax-endpoint.service"),
    )
    .expect("the unit");
    let mtu = unit
        .lines()
        .find_map(|line| line.strip_prefix("Environment=VIRTAX_LINK_MTU="))
        .expect("the unit says the size");
    host.inside(&format!(
        "set -a; . {root}/etc/virtax/endpoint.env; VIRTAX_LINK_MTU={mtu}; set +a; {root}/usr/local/lib/virtax/virtax-endpoint",
        root = root.path().display()
    ));
    let differs = format!(
        "{}{}{}endpoint_differs {} {AT} {ENDPOINT} ens-a ens-b",
        function("endpoint_carried"),
        function("endpoint_settings"),
        function("endpoint_differs"),
        root.path().display()
    );
    assert_eq!(
        host.inside(&differs),
        "",
        "the host's own start alone brings it all back"
    );
    assert_eq!(host.bond(), bond, "nothing of the bond changed");
}

#[test]
#[ignore = "needs CAP_NET_ADMIN: ./check runs it with sudo"]
fn as_root_flows_spread_over_the_links_a_link_down_carries_nothing_and_either_link_is_taken_in() {
    let host = Host::new("ways");
    let root = TempDir::new().expect("a directory");
    host.inside(&format!("{}\nensure_endpoint", installing(root.path())));
    let (h, s) = (&host.host, &host.switch);
    sh(&format!(
        "ip -n {h} route add {FAR}/32 proto 254 nexthop via inet6 fe80::a dev ens-a nexthop via inet6 fe80::b dev ens-b"
    ));
    let way = |port: u16| {
        host.inside(&format!(
            "ip route get {FAR} from {ENDPOINT} ipproto udp sport {port} dport 4789"
        ))
    };
    let ways: Vec<String> = (40_000..40_064).map(way).collect();
    assert!(
        ways.iter().any(|said| said.contains("dev ens-a")),
        "{ways:?}"
    );
    assert!(
        ways.iter().any(|said| said.contains("dev ens-b")),
        "{ways:?}"
    );
    for port in 40_000..40_016 {
        assert_eq!(way(port), way(port), "one flow keeps to one link");
    }
    sh(&format!(
        "ip -n {s} link set sa down
for _ in $(seq 50); do ip -n {h} route show {FAR} | grep -q 'dev ens-a .*linkdown' && break; sleep 0.1; done"
    ));
    for port in 40_000..40_064 {
        let said = way(port);
        assert!(
            said.contains("dev ens-b"),
            "a link whose carrier is gone carries nothing once the kernel has seen it go: {said}"
        );
    }
    sh(&format!(
        "ip -n {s} link set sa up
ip -n {h} route del {FAR}/32
ip -n {h} route add {FAR}/32 dev ens-b
ip -n {s} route add {ENDPOINT}/32 dev sa
sleep 1"
    ));
    let ping = run(&format!(
        "ip netns exec {s} ping -c 1 -W 2 -I {FAR} {ENDPOINT}"
    ));
    assert!(
        ping.status.success(),
        "what arrives by ens-a is taken though the answer leaves by ens-b: {}",
        String::from_utf8_lossy(&ping.stdout)
    );
}
