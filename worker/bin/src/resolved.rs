use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often every name is resolved again.
pub const EVERY: Duration = Duration::from_secs(30);
/// How long one name's resolving may take before it counts as failed.
const AT_MOST: Duration = Duration::from_secs(5);

/// The IPv4 addresses of the nodes whose address is a host name, as last
/// resolved: resolving happens aside, never while the routes are made, and a
/// name whose resolving fails keeps the addresses it had.
#[derive(Default)]
pub struct Resolved {
    known: Mutex<BTreeMap<String, Vec<Ipv4Addr>>>,
    wanted: Mutex<BTreeSet<String>>,
    asked: tokio::sync::Notify,
}

/// A node's address as the configuration or the state gives it.
pub enum At<'a> {
    Address(IpAddr),
    Name(&'a str),
}

impl<'a> At<'a> {
    pub fn of(at: &'a str) -> Self {
        match at.parse() {
            Ok(address) => Self::Address(address),
            Err(_) => Self::Name(at),
        }
    }
}

impl Resolved {
    /// The addresses last known for `names`, which become the names
    /// resolved from now on; a name not asked for before is resolved at once,
    /// and has none until then.
    pub fn addresses<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> Vec<Ipv4Addr> {
        let names: BTreeSet<String> = names.into_iter().map(str::to_owned).collect();
        let fresh = {
            let mut wanted = lock(&self.wanted);
            let fresh = !names.is_subset(&wanted);
            wanted.clone_from(&names);
            fresh
        };
        if fresh {
            self.asked.notify_one();
        }
        let mut known = lock(&self.known);
        known.retain(|name, _| names.contains(name));
        names
            .iter()
            .filter_map(|name| known.get(name))
            .flatten()
            .copied()
            .collect()
    }

    /// For tests: as if `name` had last resolved to `addresses`.
    #[cfg(test)]
    pub fn knowing(name: &str, addresses: &[Ipv4Addr]) -> Self {
        let resolved = Self::default();
        lock(&resolved.wanted).insert(name.to_owned());
        lock(&resolved.known).insert(name.to_owned(), addresses.to_vec());
        resolved
    }

    /// Resolves every name asked for with `resolve`, at once when one is
    /// new and every `every` besides, and calls `changed` whenever a name's
    /// addresses change. A failed or empty answer changes nothing.
    pub async fn keep<R, F>(self: Arc<Self>, resolve: R, every: Duration, changed: impl Fn())
    where
        R: Fn(String) -> F,
        F: Future<Output = std::io::Result<Vec<Ipv4Addr>>>,
    {
        loop {
            let names: Vec<String> = lock(&self.wanted).iter().cloned().collect();
            let mut moved = false;
            for name in names {
                let answer = tokio::time::timeout(AT_MOST, resolve(name.clone())).await;
                let mut found = match answer {
                    Ok(Ok(found)) if !found.is_empty() => found,
                    Ok(Ok(_)) => {
                        tracing::warn!(%name, "a node's name resolves to no IPv4 address: its last addresses are kept");
                        continue;
                    }
                    Ok(Err(error)) => {
                        tracing::warn!(%name, %error, "a node's name does not resolve: its last addresses are kept");
                        continue;
                    }
                    Err(_) => {
                        tracing::warn!(%name, "a node's name took too long to resolve: its last addresses are kept");
                        continue;
                    }
                };
                found.sort_unstable();
                found.dedup();
                let still_wanted = lock(&self.wanted).contains(&name);
                if still_wanted {
                    let before = lock(&self.known).insert(name, found.clone());
                    moved |= before.as_ref() != Some(&found);
                }
            }
            if moved {
                changed();
            }
            tokio::select! {
                () = self.asked.notified() => {}
                () = tokio::time::sleep(every) => {}
            }
        }
    }
}

/// Every IPv4 address `name` resolves to.
pub async fn resolve(name: String) -> std::io::Result<Vec<Ipv4Addr>> {
    Ok(tokio::net::lookup_host((name.as_str(), 0))
        .await?
        .filter_map(|found| match found.ip() {
            IpAddr::V4(address) => Some(address),
            IpAddr::V6(_) => None,
        })
        .collect())
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;

    const CONTROL: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 30);
    const MOVED: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 31);

    async fn settled(resolved: &Resolved, name: &str, wanted: &[Ipv4Addr]) {
        for _ in 0..200 {
            if resolved.addresses([name]) == wanted {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "{name} never came to {wanted:?}: {:?}",
            resolved.addresses([name])
        );
    }

    #[tokio::test]
    async fn a_name_is_resolved_aside_and_its_addresses_follow_the_answer() {
        let resolved = Arc::new(Resolved::default());
        let answer = Arc::new(Mutex::new(vec![CONTROL]));
        let changes = Arc::new(AtomicUsize::new(0));
        assert!(resolved.addresses(["ctl.example"]).is_empty());
        let kept = {
            let answer = Arc::clone(&answer);
            let changes = Arc::clone(&changes);
            tokio::spawn(Arc::clone(&resolved).keep(
                move |_| {
                    let found = lock(&answer).clone();
                    async move { Ok(found) }
                },
                Duration::from_millis(20),
                move || {
                    changes.fetch_add(1, Ordering::SeqCst);
                },
            ))
        };
        settled(&resolved, "ctl.example", &[CONTROL]).await;
        assert_eq!(changes.load(Ordering::SeqCst), 1);
        *lock(&answer) = vec![MOVED, CONTROL, MOVED];
        settled(&resolved, "ctl.example", &[CONTROL, MOVED]).await;
        assert_eq!(changes.load(Ordering::SeqCst), 2);
        assert!(resolved.addresses([]).is_empty());
        kept.abort();
    }

    #[tokio::test]
    async fn a_resolver_that_fails_keeps_the_last_addresses() {
        let resolved = Arc::new(Resolved::default());
        let failing = Arc::new(AtomicBool::new(false));
        let tried = Arc::new(AtomicUsize::new(0));
        resolved.addresses(["ctl.example"]);
        let kept = {
            let failing = Arc::clone(&failing);
            let tried = Arc::clone(&tried);
            tokio::spawn(Arc::clone(&resolved).keep(
                move |_| {
                    tried.fetch_add(1, Ordering::SeqCst);
                    let fails = failing.load(Ordering::SeqCst);
                    async move {
                        if fails {
                            Err(std::io::Error::other("no name server answers"))
                        } else {
                            Ok(vec![CONTROL])
                        }
                    }
                },
                Duration::from_millis(20),
                || {},
            ))
        };
        settled(&resolved, "ctl.example", &[CONTROL]).await;
        failing.store(true, Ordering::SeqCst);
        let before = tried.load(Ordering::SeqCst);
        while tried.load(Ordering::SeqCst) < before + 3 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(resolved.addresses(["ctl.example"]), [CONTROL]);
        kept.abort();
    }
}
