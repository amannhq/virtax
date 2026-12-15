mod keys;
mod standing;
mod text;
mod wire;

#[cfg(debug_assertions)]
pub use keys::DEVELOPMENT;
pub use keys::{Key, KeyId, Keys};
pub use standing::{At, Licensed};
pub use text::Rejection;

use std::fmt;
use std::str::FromStr;

pub const FORMAT: u32 = 1;
pub const MOST_BYTES: usize = 4096;
pub const EXPIRING_SOON_DAYS: u32 = 30;
pub const GRACE_AT_MOST_DAYS: u32 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LicenseId([u8; 16]);

impl LicenseId {
    pub const fn new(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub const fn bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for LicenseId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        hex(&self.0, f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClusterId([u8; 16]);

impl ClusterId {
    pub const fn new(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub const fn bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for ClusterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        hex(&self.0, f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a cluster's id is 32 hex digits, in lower case")]
pub struct NotAClusterId;

impl FromStr for ClusterId {
    type Err = NotAClusterId;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digits = text.as_bytes();
        if digits.len() != 32 {
            return Err(NotAClusterId);
        }
        let mut bytes = [0; 16];
        for (byte, [high, low]) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
            *byte = (digit(*high)? << 4) | digit(*low)?;
        }
        Ok(Self(bytes))
    }
}

fn digit(c: u8) -> Result<u8, NotAClusterId> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        _ => Err(NotAClusterId),
    }
}

fn hex(bytes: &[u8], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    bytes.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Feature {
    UsageReportsOptOut,
}

impl Feature {
    pub const ALL: [Self; 1] = [Self::UsageReportsOptOut];

    pub const fn number(self) -> u32 {
        match self {
            Self::UsageReportsOptOut => 1,
        }
    }

    pub fn of_number(number: u32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|feature| feature.number() == number)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::UsageReportsOptOut => "usage-reports-opt-out",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Terms {
    Noncommercial,
    SmallCompany,
    Evaluation,
    Commercial,
}

impl Terms {
    pub const ALL: [Self; 4] = [
        Self::Noncommercial,
        Self::SmallCompany,
        Self::Evaluation,
        Self::Commercial,
    ];

    pub const fn number(self) -> u32 {
        match self {
            Self::Noncommercial => 1,
            Self::SmallCompany => 2,
            Self::Evaluation => 3,
            Self::Commercial => 4,
        }
    }

    pub fn of_number(number: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|terms| terms.number() == number)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Noncommercial => "noncommercial",
            Self::SmallCompany => "small-company",
            Self::Evaluation => "evaluation",
            Self::Commercial => "commercial",
        }
    }

    pub const fn said(self) -> &'static str {
        match self {
            Self::Noncommercial => "Noncommercial use",
            Self::SmallCompany => "Small Company Exception",
            Self::Evaluation => "Evaluation",
            Self::Commercial => "Commercial license",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct License {
    pub id: LicenseId,
    pub licensee: String,
    pub issued: At,
    pub expires: At,
    pub grace_days: u32,
    pub terms: Option<Terms>,
    pub cluster: Option<ClusterId>,
    pub features: Vec<Feature>,
}

impl License {
    pub fn has(&self, feature: Feature) -> bool {
        self.features.contains(&feature)
    }
}

pub fn read(text: &str, cluster: Option<&ClusterId>) -> Result<License, Rejection> {
    Keys::BUILT.read(text, cluster)
}

pub fn read_for_any_cluster(text: &str) -> Result<License, Rejection> {
    Keys::BUILT.read_for_any_cluster(text)
}

pub fn licensed(text: Option<&str>, cluster: Option<&ClusterId>, now: At) -> Licensed {
    Keys::BUILT.licensed(text, cluster, now)
}
