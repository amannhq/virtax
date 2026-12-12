//! The public names the cluster serves (hosts, zones and certificates), the
//! secrets it keeps (stores, API keys and registry credentials) and the
//! memory regions of machines, held as tables.

use super::derived::{Derived, LayerRef};
use super::kinds::Feeds;
use super::table::{Field, Kind, NoIndexes, Table};
use crate::proto;

/// The hosts served under a name, by id: a create puts its host last, a
/// remove takes it out, and every other write is in place. No two hosts
/// share a hostname, and a host's hostname never changes.
pub struct Hosts;

crate::index!(
    /// A host by its hostname, which no two hosts share.
    pub unique HostByHostname on Hosts: String = |host: &proto::Host| Some(
        host.hostname.clone()
    )
);
crate::index!(
    /// A host by the machine it goes to.
    pub HostByMachine on Hosts: String = |host: &proto::Host| host
        .to
        .as_ref()
        .map(|to| to.machine.clone())
);
crate::index!(
    /// A host by the certificate it shows.
    pub HostByCertificate on Hosts: String = |host: &proto::Host| host.certificate.clone()
);
crate::index!(
    /// A host by the zone the cluster answers its name in.
    pub HostByZone on Hosts: String = |host: &proto::Host| match &host.dns {
        Some(proto::host::Dns::Cluster(by)) => Some(by.zone.clone()),
        _ => None,
    }
);
crate::indexes!(pub HostIndexes for Hosts {
    HostByMachine, HostByCertificate, HostByZone; unique HostByHostname
});

impl Field for Hosts {
    const FIELD: &'static str = "hosts";
    type Key = String;
    type Row = proto::Host;
}

impl Kind for Hosts {
    type Indexes = HostIndexes;

    fn key(row: &proto::Host) -> String {
        row.id.clone()
    }
}

crate::ordered!(Hosts => "hosts_taken");

impl Table<Hosts> {
    /// The host of `hostname`, if any.
    pub fn named(&self, hostname: &str) -> Option<&proto::Host> {
        self.on::<HostByHostname>(&hostname.to_owned()).next()
    }
}

/// The zones the cluster answers for, by id, each with its records: a
/// create puts its zone last, a remove takes it out, and every other write
/// is in place. Which zone holds a name is the first in blob order whose
/// domain the name is under.
pub struct Zones;

impl Field for Zones {
    const FIELD: &'static str = "zones";
    type Key = String;
    type Row = proto::Zone;
}

crate::index!(
    /// A zone by its domain's labels, last first, joined by dots: the zones
    /// a name is under hold one of its own labels' runs from the last, and
    /// the zones under a domain lie together after its own.
    pub ZoneByDomain on Zones: String = |zone: &proto::Zone| Some(labels_last_first(&zone.domain))
);
crate::indexes!(pub ZoneIndexes for Zones { ZoneByDomain });

/// `name`'s labels, last first, joined by dots: `a.example.com` is
/// `com.example.a`. A name is under a domain (it is the domain or ends with
/// a dot and the domain) exactly when the domain's labels are the last of
/// its own.
pub fn labels_last_first(name: &str) -> String {
    name.split('.').rev().collect::<Vec<_>>().join(".")
}

impl Kind for Zones {
    type Indexes = ZoneIndexes;

    fn key(row: &proto::Zone) -> String {
        row.id.clone()
    }
}

crate::ordered!(Zones => "zones_taken");

impl Table<Zones> {
    /// The zones `name` is under, in blob order: the first is the one that
    /// holds the name.
    pub fn over(&self, name: &str) -> impl DoubleEndedIterator<Item = &proto::Zone> {
        let labels: Vec<&str> = name.split('.').rev().collect();
        let mut found: Vec<&proto::Zone> = Vec::new();
        let mut domains = 0;
        for last in 1..=labels.len() {
            let domain = labels[..last].join(".");
            let before = found.len();
            found.extend(self.by_in_order::<ZoneByDomain>(domain.clone()..=domain));
            if found.len() > before {
                domains += 1;
            }
        }
        if domains > 1 {
            let keys: Vec<String> = found.iter().map(|zone| zone.id.clone()).collect();
            found = self.in_order_of(&keys).collect();
        }
        found.into_iter()
    }

    /// The zones `domain` is under or that are under it, in blob order.
    pub fn overlapping(&self, domain: &str) -> impl DoubleEndedIterator<Item = &proto::Zone> {
        let own = labels_last_first(domain);
        let below = format!("{own}.")..format!("{own}/");
        let mut keys: Vec<String> = self.over(domain).map(|zone| zone.id.clone()).collect();
        keys.extend(self.by::<ZoneByDomain>(below).map(|zone| zone.id.clone()));
        self.in_order_of(&keys).collect::<Vec<_>>().into_iter()
    }
}

/// The certificates the cluster shows, by id, with their sealed keys: each
/// is put last when made and written in place after.
pub struct Certificates;

crate::index!(
    /// A certificate by the one host it was issued for alone.
    pub CertificateByAlone on Certificates: String = |kept: &proto::KeptCertificate| kept
        .alone
        .clone()
);
crate::index!(
    /// A certificate kept in secrets by each secret it is kept in, as
    /// (store, name).
    pub CertificateBySecret on Certificates: (String, String) = |kept: &proto::KeptCertificate| kept
        .certificate
        .as_ref()
        .and_then(|certificate| match &certificate.source {
            Some(proto::certificate::Source::Secrets(from)) => Some(from),
            _ => None,
        })
        .into_iter()
        .flat_map(|from| from.certificate.iter().chain(from.key.iter()))
        .map(|secret| (secret.store.clone(), secret.name.clone()))
        .collect::<std::collections::BTreeSet<_>>()
);
crate::index!(
    /// A certificate by its state, for counting each state's certificates.
    pub CertificateByState on Certificates: i32 = |kept: &proto::KeptCertificate| kept
        .certificate
        .as_ref()
        .map(|certificate| certificate.state)
);
crate::index!(
    /// An issued certificate by when it expires, as (seconds, nanos): the
    /// first is the soonest to expire.
    pub CertificateIssuedByExpiry on Certificates: (i64, i32) = |kept: &proto::KeptCertificate| kept
        .certificate
        .as_ref()
        .filter(|certificate| certificate.state() == proto::certificate::State::Issued)
        .and_then(|certificate| certificate.expires.as_ref())
        .map(|expires| (expires.seconds, expires.nanos))
);
crate::indexes!(pub CertificateIndexes for Certificates {
    CertificateByAlone, CertificateBySecret, CertificateByState, CertificateIssuedByExpiry
});

impl Field for Certificates {
    const FIELD: &'static str = "certificates";
    type Key = String;
    type Row = proto::KeptCertificate;
}

impl Kind for Certificates {
    type Indexes = CertificateIndexes;

    fn key(row: &proto::KeptCertificate) -> String {
        row.certificate
            .as_ref()
            .map(|certificate| certificate.id.clone())
            .unwrap_or_default()
    }

    fn keyed(row: &proto::KeptCertificate) -> bool {
        row.certificate.is_some()
    }
}

crate::ordered!(Certificates => "certificates_taken");

/// The stores of secrets, by id, with their sealed values: each is put last
/// when made and written in place after.
pub struct Stores;

impl Field for Stores {
    const FIELD: &'static str = "stores";
    type Key = String;
    type Row = proto::KeptStore;
}

impl Kind for Stores {
    type Indexes = NoIndexes;

    fn key(row: &proto::KeptStore) -> String {
        row.store
            .as_ref()
            .map(|store| store.id.clone())
            .unwrap_or_default()
    }

    fn keyed(row: &proto::KeptStore) -> bool {
        row.store.is_some()
    }
}

crate::ordered!(Stores => "stores_taken");

/// The API keys, by id, with the hash of each one's secret: each is put
/// last when made and written in place after.
pub struct Keys;

crate::index!(
    /// A key by the hash of its secret: a caller is signed in with the
    /// first unexpired key of its hash in blob order.
    pub KeyByHash on Keys: Vec<u8> = |kept: &proto::KeptKey| Some(kept.hash.clone())
);
crate::index!(
    /// A key by the person it is of: a person's keys are listed in blob
    /// order.
    pub KeyByOf on Keys: String = |kept: &proto::KeptKey| kept
        .key
        .as_ref()
        .map(|key| key.of.clone())
);
crate::indexes!(pub KeyIndexes for Keys { KeyByHash, KeyByOf });

impl Field for Keys {
    const FIELD: &'static str = "keys";
    type Key = String;
    type Row = proto::KeptKey;
}

impl Kind for Keys {
    type Indexes = KeyIndexes;

    fn key(row: &proto::KeptKey) -> String {
        row.key
            .as_ref()
            .map(|key| key.id.clone())
            .unwrap_or_default()
    }

    fn keyed(row: &proto::KeptKey) -> bool {
        row.key.is_some()
    }
}

crate::ordered!(Keys => "keys_taken");

impl Table<Keys> {
    /// The keys whose secret hashes to `hash`, in blob order.
    pub fn hashed(&self, hash: &[u8]) -> impl Iterator<Item = &proto::KeptKey> {
        let hash = hash.to_vec();
        self.by_in_order::<KeyByHash>(hash.clone()..=hash)
    }

    /// The keys of `person`, in blob order.
    pub fn of_person(&self, person: &str) -> impl Iterator<Item = &proto::KeptKey> {
        let person = person.to_owned();
        self.by_in_order::<KeyByOf>(person.clone()..=person)
    }
}

/// The credentials images are fetched with, by id, with their sealed
/// passwords: each is put last when made and written in place after.
pub struct Credentials;

impl Field for Credentials {
    const FIELD: &'static str = "credentials";
    type Key = String;
    type Row = proto::KeptCredential;
}

crate::index!(
    /// A credential whose password is a secret by that secret, as (store,
    /// name).
    pub CredentialBySecret on Credentials: (String, String) = |kept: &proto::KeptCredential| kept
        .credential
        .as_ref()
        .and_then(|credential| credential.secret.as_ref())
        .map(|secret| (secret.store.clone(), secret.name.clone()))
);
crate::indexes!(pub CredentialIndexes for Credentials { CredentialBySecret });

impl Kind for Credentials {
    type Indexes = CredentialIndexes;

    fn key(row: &proto::KeptCredential) -> String {
        row.credential
            .as_ref()
            .map(|credential| credential.id.clone())
            .unwrap_or_default()
    }

    fn keyed(row: &proto::KeptCredential) -> bool {
        row.credential.is_some()
    }
}

crate::ordered!(Credentials => "credentials_taken");

/// A machine's memory region as the agreed state lists it, with its ordinal
/// among the regions its machine reported: written and read as the
/// `MachineRegion` alone, so the agreed bytes are the list's. The ordinal is
/// given as the rows are put, and as a whole state is taken in (each
/// machine's rows numbered 0, 1, ... in the list's order).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Region {
    pub ordinal: u64,
    pub region: proto::MachineRegion,
}

impl prost::Message for Region {
    fn encode_raw(&self, buf: &mut impl prost::bytes::BufMut) {
        self.region.encode_raw(buf);
    }

    fn merge_field(
        &mut self,
        tag: u32,
        wire_type: prost::encoding::WireType,
        buf: &mut impl prost::bytes::Buf,
        ctx: prost::encoding::DecodeContext,
    ) -> Result<(), prost::DecodeError> {
        self.region.merge_field(tag, wire_type, buf, ctx)
    }

    fn encoded_len(&self) -> usize {
        self.region.encoded_len()
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

/// The memory regions of machines, by machine and ordinal: a machine's
/// report takes out all of its rows and puts the reported ones in its order,
/// so they go last, and a machine stopped, hibernated, moved or removed has
/// all of its rows taken out. A machine's ordinals run from 0 with no gap,
/// and its rows in key order are its rows in blob order.
pub struct Regions;

impl Field for Regions {
    const FIELD: &'static str = "regions";
    type Key = (String, u64);
    type Row = Region;
}

impl Kind for Regions {
    type Indexes = NoIndexes;

    fn key(row: &Region) -> (String, u64) {
        (row.region.machine.clone(), row.ordinal)
    }

    /// A region's ordinal is in its key alone, never in its bytes.
    fn kept_under(key: &(String, u64), row: Region) -> Region {
        Region {
            ordinal: key.1,
            ..row
        }
    }

    fn taken_in(rows: Vec<Region>) -> Vec<Region> {
        let mut next: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
        rows.into_iter()
            .map(|region| {
                let ordinal = next.entry(region.region.machine.clone()).or_insert(0);
                let numbered = Region {
                    ordinal: *ordinal,
                    region: region.region,
                };
                *ordinal += 1;
                numbered
            })
            .collect()
    }
}

/// A region refers to each memory layer it names, once for each time.
impl Feeds for Regions {
    fn feed(derived: &mut Derived, before: Option<&Region>, after: Option<&Region>) {
        let layers = |row: Option<&Region>| {
            row.into_iter()
                .flat_map(|row| row.region.layers.iter())
                .map(|layer| LayerRef::Memory(layer.clone()))
                .collect::<Vec<_>>()
        };
        derived.layers.moved(layers(before), layers(after));
    }
}

impl Table<Regions> {
    /// The regions of `machine`, in their order.
    pub fn of_machine(&self, machine: &str) -> impl Iterator<Item = &proto::MachineRegion> {
        self.scan((machine.to_owned(), 0)..=(machine.to_owned(), u64::MAX))
            .map(|row| &row.region)
    }
}

#[cfg(test)]
impl super::State {
    /// Puts `regions` into a state that holds none, as a whole state listing
    /// them in this order is taken in: each machine's numbered from 0.
    pub(crate) fn put_regions(&mut self, regions: impl IntoIterator<Item = proto::MachineRegion>) {
        let rows = regions
            .into_iter()
            .map(|region| Region { ordinal: 0, region })
            .collect();
        let Ok(()) = self.put_many::<Regions>(Regions::taken_in(rows));
    }
}
