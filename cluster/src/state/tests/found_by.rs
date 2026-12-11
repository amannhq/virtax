//! The indexes that replace walks of hosts, zones, certificates and
//! credentials find what the walks found, and finding costs the same for any
//! number of rows.

use std::collections::BTreeSet;

use crate::apply::under;
use crate::proto;
use crate::state::table::cost_of;
use crate::state::{
    CertificateBySecret, Certificates, CredentialBySecret, Credentials, HostByCertificate,
    HostByZone, Hosts, State, Zones,
};
use virtax_machine::proto as model;

struct Rolls(u64);

impl Rolls {
    fn roll(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[usize::try_from(self.roll(from.len() as u64)).expect("small")]
    }
}

const LABELS: [&str; 5] = ["a", "b", "example", "com", ""];

/// A name of one to four labels, empty ones among them, sometimes with a
/// dot at its end: names no create would take, as a state taken in may
/// hold them.
fn name(dice: &mut Rolls) -> String {
    let labels: Vec<&str> = (0..=dice.roll(4)).map(|_| dice.pick(&LABELS)).collect();
    labels.join(".")
}

fn empty() -> State {
    State::from(proto::State::default())
}

fn ids<'a>(zones: impl Iterator<Item = &'a proto::Zone>) -> Vec<String> {
    zones.map(|zone| zone.id.clone()).collect()
}

/// The zones over a name, and the zones a domain overlaps, are the ones a
/// walk of the zones in blob order finds, in that order, nested and
/// repeated domains among them.
#[test]
fn zones_by_domain_are_the_zones_a_walk_finds() {
    let mut dice = Rolls(0x2545_f491_4f6c_dd1d);
    for round in 0..300 {
        let mut state = empty();
        for at in 0..dice.roll(8) {
            assert!(
                state
                    .put::<Zones>(proto::Zone {
                        id: format!("z-{at}-{}", dice.roll(100)),
                        domain: name(&mut dice),
                        ..Default::default()
                    })
                    .is_ok()
            );
        }
        let zones = state.table::<Zones>();
        for _ in 0..20 {
            let name = name(&mut dice);
            assert_eq!(
                ids(zones.over(&name)),
                ids(zones.in_order().filter(|zone| under(&name, &zone.domain))),
                "round {round}: the zones over {name:?}"
            );
            assert_eq!(
                ids(zones.overlapping(&name)),
                ids(zones
                    .in_order()
                    .filter(|zone| under(&name, &zone.domain) || under(&zone.domain, &name))),
                "round {round}: the zones {name:?} overlaps"
            );
        }
    }
}

/// The hosts of a certificate and of a zone are the hosts a walk finds.
#[test]
fn hosts_by_certificate_and_by_zone_are_the_hosts_a_walk_finds() {
    let mut dice = Rolls(0x9e37_79b9_7f4a_7c15);
    let values = ["c-1", "c-2", "z-1", "z-2"];
    for round in 0..200 {
        let mut state = empty();
        for at in 0..dice.roll(12) {
            let certificate = (dice.roll(3) > 0).then(|| String::from(dice.pick(&values)));
            let dns = match dice.roll(3) {
                0 => Some(proto::host::Dns::Cluster(proto::host::ByCluster {
                    zone: String::from(dice.pick(&values)),
                })),
                1 => Some(proto::host::Dns::Owner(proto::host::ByOwner::default())),
                _ => None,
            };
            state
                .put::<Hosts>(proto::Host {
                    id: format!("h-{at}"),
                    hostname: format!("h{at}.test"),
                    certificate,
                    dns,
                    ..Default::default()
                })
                .expect("a fresh hostname");
        }
        let hosts = state.table::<Hosts>();
        for value in values {
            let value = String::from(value);
            let by_certificate: BTreeSet<&str> = hosts
                .on::<HostByCertificate>(&value)
                .map(|host| host.id.as_str())
                .collect();
            let walked: BTreeSet<&str> = hosts
                .in_order()
                .filter(|host| host.certificate.as_ref() == Some(&value))
                .map(|host| host.id.as_str())
                .collect();
            assert_eq!(by_certificate, walked, "round {round}: certificate {value}");
            assert_eq!(
                hosts.count::<HostByCertificate>(&value),
                walked.len() as u64
            );
            let by_zone: BTreeSet<&str> = hosts
                .on::<HostByZone>(&value)
                .map(|host| host.id.as_str())
                .collect();
            let walked: BTreeSet<&str> = hosts
                .in_order()
                .filter(|host| {
                    matches!(&host.dns, Some(proto::host::Dns::Cluster(by)) if by.zone == value)
                })
                .map(|host| host.id.as_str())
                .collect();
            assert_eq!(by_zone, walked, "round {round}: zone {value}");
            assert_eq!(hosts.count::<HostByZone>(&value), walked.len() as u64);
        }
    }
}

fn secret(store: &str, name: &str) -> model::SecretRef {
    model::SecretRef {
        store: String::from(store),
        name: String::from(name),
    }
}

/// The certificates and credentials that name a secret are the ones a walk
/// finds, a certificate whose chain and key are one secret among them.
#[test]
fn certificates_and_credentials_by_secret_are_the_ones_a_walk_finds() {
    let mut dice = Rolls(0x5851_f42d_4c95_7f2d);
    let stores = ["s-1", "s-2"];
    let names = ["tls", "key", "password"];
    for round in 0..200 {
        let mut state = empty();
        for at in 0..dice.roll(10) {
            let source = match dice.roll(3) {
                0 => Some(proto::certificate::Source::Secrets(
                    proto::certificate::FromSecrets {
                        certificate: Some(secret(dice.pick(&stores), dice.pick(&names))),
                        key: (dice.roll(4) > 0)
                            .then(|| secret(dice.pick(&stores), dice.pick(&names))),
                    },
                )),
                1 => Some(proto::certificate::Source::Issuer(
                    proto::certificate::FromIssuer {
                        issuer: String::from("i"),
                    },
                )),
                _ => None,
            };
            assert!(
                state
                    .put::<Certificates>(proto::KeptCertificate {
                        certificate: Some(proto::Certificate {
                            id: format!("c-{at}"),
                            source,
                            ..Default::default()
                        }),
                        ..Default::default()
                    })
                    .is_ok()
            );
            let credential = proto::KeptCredential {
                credential: Some(model::RegistryCredential {
                    id: format!("r-{at}"),
                    secret: (dice.roll(3) > 0)
                        .then(|| secret(dice.pick(&stores), dice.pick(&names))),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let Ok(_) = state.put::<Credentials>(credential);
        }
        for store in stores {
            for name in names {
                let named = secret(store, name);
                let key = (String::from(store), String::from(name));
                let certificates = state.table::<Certificates>();
                let found: BTreeSet<String> = certificates
                    .on::<CertificateBySecret>(&key)
                    .filter_map(|kept| kept.certificate.as_ref())
                    .map(|certificate| certificate.id.clone())
                    .collect();
                let walked: BTreeSet<String> = certificates
                    .in_order()
                    .filter_map(|kept| kept.certificate.as_ref())
                    .filter(|certificate| {
                        matches!(&certificate.source, Some(proto::certificate::Source::Secrets(from))
                            if from.certificate.as_ref() == Some(&named) || from.key.as_ref() == Some(&named))
                    })
                    .map(|certificate| certificate.id.clone())
                    .collect();
                assert_eq!(found, walked, "round {round}: certificates of {key:?}");
                assert_eq!(
                    certificates.count::<CertificateBySecret>(&key),
                    walked.len() as u64
                );
                let credentials = state.table::<Credentials>();
                let found: BTreeSet<String> = credentials
                    .on::<CredentialBySecret>(&key)
                    .filter_map(|kept| kept.credential.as_ref())
                    .map(|credential| credential.id.clone())
                    .collect();
                let walked: BTreeSet<String> = credentials
                    .in_order()
                    .filter_map(|kept| kept.credential.as_ref())
                    .filter(|credential| credential.secret.as_ref() == Some(&named))
                    .map(|credential| credential.id.clone())
                    .collect();
                assert_eq!(found, walked, "round {round}: credentials of {key:?}");
            }
        }
    }
}

/// `rows` zones, hosts, certificates and credentials, one of each naming
/// what the lookups below ask for and the rest naming other things.
fn many(rows: usize) -> State {
    let mut state = empty();
    for at in 0..rows {
        assert!(
            state
                .put::<Zones>(proto::Zone {
                    id: format!("z-{at}"),
                    domain: format!("d{at}.test"),
                    ..Default::default()
                })
                .is_ok()
        );
        state
            .put::<Hosts>(proto::Host {
                id: format!("h-{at}"),
                hostname: format!("h.d{at}.test"),
                certificate: Some(format!("c-{at}")),
                dns: Some(proto::host::Dns::Cluster(proto::host::ByCluster {
                    zone: format!("z-{at}"),
                })),
                ..Default::default()
            })
            .expect("a fresh hostname");
        assert!(
            state
                .put::<Certificates>(proto::KeptCertificate {
                    certificate: Some(proto::Certificate {
                        id: format!("c-{at}"),
                        source: Some(proto::certificate::Source::Secrets(
                            proto::certificate::FromSecrets {
                                certificate: Some(secret("s", &format!("chain-{at}"))),
                                key: Some(secret("s", &format!("key-{at}"))),
                            },
                        )),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .is_ok()
        );
        let Ok(_) = state.put::<Credentials>(proto::KeptCredential {
            credential: Some(model::RegistryCredential {
                id: format!("r-{at}"),
                secret: Some(secret("s", &format!("password-{at}"))),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    state
}

/// Finding the zone of a name, the zones a domain overlaps, the hosts of a
/// certificate or a zone and what names a secret reads as much for a
/// thousand rows of each as for ten, and walks nothing.
#[test]
fn finding_by_an_index_costs_the_same_for_any_number_of_rows() {
    let look = |state: &State| {
        cost_of(|| {
            let _ = state.table::<Zones>().over("h.d1.test").count();
            let _ = state.table::<Zones>().overlapping("d1.test").count();
            let _ = state
                .table::<Hosts>()
                .count::<HostByCertificate>(&String::from("c-1"));
            let _ = state
                .table::<Hosts>()
                .count::<HostByZone>(&String::from("z-1"));
            let _ = state
                .table::<Certificates>()
                .count::<CertificateBySecret>(&(String::from("s"), String::from("key-1")));
            let _ = state
                .table::<Credentials>()
                .count::<CredentialBySecret>(&(String::from("s"), String::from("password-1")));
        })
    };
    let (few, lots) = (look(&many(10)), look(&many(1_000)));
    assert_eq!(few, lots);
    assert_eq!(lots.walks, 0, "{lots:?}");
}
