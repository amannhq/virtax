use crate::text::Rejection;
use crate::{EXPIRING_SOON_DAYS, License};

const DAY: i64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct At(pub i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Licensed {
    None,
    Valid(License),
    ExpiringSoon(License),
    Grace(License),
    Expired(License),
    Rejected(Rejection),
}

impl Licensed {
    pub fn at(license: License, now: At) -> Self {
        let expires = license.expires.0;
        let grace_ends = expires.saturating_add(i64::from(license.grace_days) * DAY);
        let soon = expires.saturating_sub(i64::from(EXPIRING_SOON_DAYS) * DAY);
        match now.0 {
            now if now > grace_ends => Self::Expired(license),
            now if now > expires => Self::Grace(license),
            now if now >= soon => Self::ExpiringSoon(license),
            _ => Self::Valid(license),
        }
    }

    pub const fn license(&self) -> Option<&License> {
        match self {
            Self::Valid(license)
            | Self::ExpiringSoon(license)
            | Self::Grace(license)
            | Self::Expired(license) => Some(license),
            Self::None | Self::Rejected(_) => None,
        }
    }

    pub const fn name(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Valid(_) => "valid",
            Self::ExpiringSoon(_) => "expiring-soon",
            Self::Grace(_) => "grace",
            Self::Expired(_) => "expired",
            Self::Rejected(_) => "rejected",
        }
    }

    pub const fn stands(&self) -> bool {
        matches!(
            self,
            Self::Valid(_) | Self::ExpiringSoon(_) | Self::Grace(_)
        )
    }
}
