mod dhcp;
mod net;

use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use nix::fcntl::{OFlag, openat, renameat};
use nix::sys::stat::Mode;
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout};

use crate::files::Place;
use dhcp::{Kind, Settings, Xid};
use net::Net;

const LOOK: Duration = Duration::from_secs(2);
const WAIT: Duration = Duration::from_secs(2);
const TRIES: usize = 4;
const AGAIN: Duration = Duration::from_secs(10);
const SERVER: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::BROADCAST, 67);

enum Asked {
    Asking,
    Settled {
        settings: Settings,
        again: Option<Instant>,
    },
    Unanswered {
        again: Instant,
    },
}

enum Unsettled {
    Io(io::Error),
    NoAnswer,
    Refused,
}

impl std::fmt::Display for Unsettled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::NoAnswer => formatter.write_str("no answer"),
            Self::Refused => formatter.write_str("refused"),
        }
    }
}

impl From<io::Error> for Unsettled {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub async fn run(place: impl Fn() -> Option<Place>) {
    match net::loopback() {
        Ok(()) => tracing::info!("the loopback is up"),
        Err(error) => tracing::warn!(%error, "cannot bring the loopback up"),
    }
    let mut asked = BTreeMap::<Net, Asked>::new();
    let mut asking = JoinSet::new();
    let mut written = None::<Vec<Ipv4Addr>>;
    let mut look = tokio::time::interval(LOOK);
    loop {
        tokio::select! {
            _ = look.tick() => {
                match net::nets() {
                    Ok(nets) => {
                        asked.retain(|net, _| nets.contains(net));
                        let now = Instant::now();
                        for net in nets {
                            let due = match asked.get(&net) {
                                None => true,
                                Some(Asked::Asking) => false,
                                Some(Asked::Settled { again, .. }) => again.is_some_and(|again| again <= now),
                                Some(Asked::Unanswered { again }) => *again <= now,
                            };
                            if due {
                                asked.insert(net.clone(), Asked::Asking);
                                asking.spawn(async move {
                                    let settled = settle(&net).await;
                                    (net, settled)
                                });
                            }
                        }
                    }
                    Err(error) => tracing::warn!(%error, "cannot list the machine's nets"),
                }
            }
            Some(Ok((net, settled))) = asking.join_next() => {
                let now = Instant::now();
                let outcome = match settled {
                    Ok(settings) => {
                        tracing::info!(%net, address = %settings.address, prefix = settings.prefix, "settled a net");
                        Asked::Settled { again: settings.renew().map(|renew| now + renew), settings }
                    }
                    Err(unsettled) => {
                        tracing::warn!(%net, %unsettled, "cannot settle a net; asking again later");
                        Asked::Unanswered { again: now + AGAIN }
                    }
                };
                if asked.contains_key(&net) {
                    asked.insert(net, outcome);
                }
            }
        }
        let servers: Vec<Ipv4Addr> = asked
            .values()
            .filter_map(|asked| match asked {
                Asked::Settled { settings, .. } => Some(settings.servers.iter().copied()),
                Asked::Asking | Asked::Unanswered { .. } => None,
            })
            .flatten()
            .fold(Vec::new(), |mut servers, server| {
                if !servers.contains(&server) {
                    servers.push(server);
                }
                servers
            });
        if !servers.is_empty()
            && written.as_ref() != Some(&servers)
            && let Some(place) = place()
        {
            match resolve(&place, &servers) {
                Ok(()) => written = Some(servers),
                Err(error) => tracing::warn!(%error, "cannot give the machine its name servers"),
            }
        }
    }
}

async fn settle(net: &Net) -> Result<Settings, Unsettled> {
    net::up(net)?;
    let hardware = net::hardware(net)?;
    let socket = net::speak(net)?;
    let heard = net::hear(net)?;
    for _ in 0..TRIES {
        let xid = Xid(u32::try_from(RandomState::new().hash_one(net) >> 32).unwrap_or(1));
        socket
            .send_to(&dhcp::discover(xid, hardware), SERVER)
            .await?;
        let Some(offer) = answer(&heard, xid, |kind| kind == Kind::Offer).await? else {
            continue;
        };
        let Some(server) = offer.server else {
            continue;
        };
        socket
            .send_to(&dhcp::request(xid, hardware, offer.yours, server), SERVER)
            .await?;
        match answer(&heard, xid, |kind| matches!(kind, Kind::Ack | Kind::Nak)).await? {
            Some(reply) if reply.kind == Kind::Ack => {
                let settings = Settings::from_ack(&reply);
                net::apply(net, &settings)?;
                return Ok(settings);
            }
            Some(_) => return Err(Unsettled::Refused),
            None => {}
        }
    }
    Err(Unsettled::NoAnswer)
}

async fn answer(
    heard: &net::Heard,
    xid: Xid,
    wanted: impl Fn(Kind) -> bool,
) -> io::Result<Option<dhcp::Reply>> {
    let until = Instant::now() + WAIT;
    let mut buffer = [0; 1500];
    loop {
        let Ok(received) = timeout(
            until.saturating_duration_since(Instant::now()),
            heard.recv(&mut buffer),
        )
        .await
        else {
            return Ok(None);
        };
        if let Some(said) = received?
            && let Ok(reply) = dhcp::parse(said)
            && reply.xid == xid
            && wanted(reply.kind)
        {
            return Ok(Some(reply));
        }
    }
}

fn resolve(place: &Place, servers: &[Ipv4Addr]) -> io::Result<()> {
    let mut text = Vec::new();
    for server in servers {
        writeln!(text, "nameserver {server}")?;
    }
    let mut file = std::fs::File::from(openat(
        place.root(),
        "etc/.resolv.conf.virtax",
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_TRUNC | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::from_bits_truncate(0o644),
    )?);
    file.write_all(&text)?;
    renameat(
        place.root(),
        "etc/.resolv.conf.virtax",
        place.root(),
        "etc/resolv.conf",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "run inside a net namespace of its own by the_loopback_comes_up_in_a_namespace_of_its_own"]
    fn inside_the_loopback_is_up() {
        net::loopback().expect("the loopback comes up");
        for at in ["127.0.0.1:0", "[::1]:0"] {
            let listener = std::net::TcpListener::bind(at).expect("the loopback has its address");
            std::net::TcpStream::connect(listener.local_addr().expect("an address"))
                .expect("the loopback answers");
        }
    }

    #[test]
    fn the_loopback_comes_up_in_a_namespace_of_its_own() {
        let status = std::process::Command::new("unshare")
            .args(["--map-root-user", "--net"])
            .arg(std::env::current_exe().expect("the test's own program"))
            .args([
                "--exact",
                "settle::tests::inside_the_loopback_is_up",
                "--ignored",
                "--quiet",
            ])
            .status()
            .expect("unshare runs");
        assert!(status.success(), "inside a namespace of its own: {status}");
    }

    #[tokio::test]
    #[ignore = "needs root and a namespace whose one net has a DHCP server on it"]
    async fn the_one_net_is_settled_by_its_server() {
        let nets = net::nets().expect("nets");
        let [net] = nets.as_slice() else {
            panic!("one net besides the loopback, not {nets:?}");
        };
        let settings = settle(net)
            .await
            .unwrap_or_else(|unsettled| panic!("unsettled: {unsettled}"));
        println!("{net}: {settings:?}");
    }

    #[tokio::test]
    #[ignore = "needs root and a namespace whose one net has a DHCP server on it"]
    async fn the_name_servers_are_given_to_the_machine() {
        let world = tempfile::tempdir().expect("world");
        std::fs::create_dir(world.path().join("etc")).expect("etc");
        std::os::unix::fs::symlink("/elsewhere", world.path().join("etc/resolv.conf"))
            .expect("link");
        let root = world.path().to_path_buf();
        let place = move || {
            let root = std::fs::File::open(&root).ok()?;
            Some(Place::new(
                root.into(),
                crate::files::User {
                    name: "root".into(),
                    uid: 0,
                    gid: 0,
                    groups: Vec::new(),
                    home: b"/root".to_vec(),
                },
            ))
        };
        let _ = timeout(Duration::from_secs(5), run(place)).await;
        let resolv = world.path().join("etc/resolv.conf");
        assert!(!resolv.is_symlink());
        let written = std::fs::read_to_string(resolv).expect("resolv.conf");
        println!("{written}");
        assert!(written.starts_with("nameserver "));
    }
}
