//! The ids the cluster gives things, each its own type so that a disk's id is never taken for a machine's.
//!
//! An id is kept exactly as the cluster gave it: it parses from any string and prints back unchanged. An id the
//! cluster does not know is answered with the matching `Missing` failure, such as
//! [`Missing::NoSuchMachine`](crate::Missing::NoSuchMachine).

use std::convert::Infallible;
use std::fmt;
use std::str::FromStr;

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// The id as the cluster gave it.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl FromStr for $name {
            type Err = Infallible;

            fn from_str(id: &str) -> Result<Self, Self::Err> {
                Ok(Self(id.to_owned()))
            }
        }

        impl From<String> for $name {
            fn from(id: String) -> Self {
                Self(id)
            }
        }

        impl From<&str> for $name {
            fn from(id: &str) -> Self {
                Self(id.to_owned())
            }
        }

        impl From<&$name> for $name {
            fn from(id: &$name) -> Self {
                id.clone()
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        #[cfg(feature = "serde")]
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    )*};
}

ids! {
    /// A machine's id, such as `mch_29fb7ca2cc2ec6ae7ac7`.
    MachineId;
    /// A disk's id.
    DiskId;
    /// A network's id.
    NetworkId;
    /// A point's id: a machine at one instant, which machines can be made from.
    PointId;
    /// A node's name, such as `worker-1`: the workers machines run on, and the control nodes.
    NodeName;
    /// A secret store's id.
    StoreId;
    /// A registry credential's id: what a disk from a private image signs in to its registry with.
    CredentialId;
    /// A range's name: outside addresses the cluster gives out, for public ports or for hosts.
    RangeName;
    /// A public port's id.
    PortId;
    /// A host's id: a name in DNS the outside reaches a machine by.
    HostId;
    /// A zone's id: a domain the cluster answers DNS for.
    ZoneId;
    /// The cluster's own id: 32 hex digits drawn at random, the same on every node and never changed.
    ClusterId;
    /// A license's own id, as boxd made it: 32 hex digits.
    LicenseId;
    /// An issuer's name, as the cluster's configuration gives it, such as `zerossl`.
    IssuerName;
    /// A certificate's id.
    CertificateId;
    /// An SSH gateway's id.
    GatewayId;
    /// The id of a key that may sign in at an SSH gateway.
    SshKeyId;
    /// An API key's id; the key's secret is an [`ApiKey`](crate::ApiKey).
    KeyId;
    /// The provider's own lasting name for a person: it stays the same when their address changes.
    PersonId;
    /// A program waiting to be paired, by the id it waits with.
    PairingId;
    /// A sign-in at a browser that has begun.
    AttemptId;
}

macro_rules! of_things {
    ($($thing:ty => $id:ident;)*) => {$(
        impl From<&$thing> for $id {
            fn from(thing: &$thing) -> Self {
                thing.id.clone()
            }
        }
    )*};
}

of_things! {
    crate::Machine => MachineId;
    crate::Disk => DiskId;
    crate::Network => NetworkId;
    crate::Point => PointId;
    crate::SecretStore => StoreId;
    crate::RegistryCredential => CredentialId;
    crate::PublicPort => PortId;
    crate::Host => HostId;
    crate::Zone => ZoneId;
    crate::Certificate => CertificateId;
    crate::Gateway => GatewayId;
    crate::SshKey => SshKeyId;
    crate::Key => KeyId;
}
