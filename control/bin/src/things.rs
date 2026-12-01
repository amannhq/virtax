use std::collections::HashMap;

use virtax_cluster::proto::{ApiKey, Certificate, Gateway, Host, Placed, PublicPort, Zone};
use virtax_machine::proto::{Disk, Matching, Network, Point, RegistryCredential, SecretStore};

pub trait Described {
    fn name(&self) -> &str;
    fn labels(&self) -> &HashMap<String, String>;
    fn tags(&self) -> &[String];
}

macro_rules! described {
    ($($thing:ty),*) => {$(
        impl Described for $thing {
            fn name(&self) -> &str {
                &self.name
            }

            fn labels(&self) -> &HashMap<String, String> {
                &self.labels
            }

            fn tags(&self) -> &[String] {
                &self.tags
            }
        }
    )*};
}

described!(
    Network,
    Disk,
    Point,
    SecretStore,
    Placed,
    ApiKey,
    PublicPort,
    Gateway,
    Host,
    Zone,
    Certificate,
    RegistryCredential
);

pub fn matches(thing: &impl Described, by: Option<&Matching>) -> bool {
    let Some(by) = by else { return true };
    by.name.as_deref().is_none_or(|name| name == thing.name())
        && by
            .labels
            .iter()
            .all(|(key, value)| thing.labels().get(key) == Some(value))
        && by.tags.iter().all(|tag| thing.tags().contains(tag))
}

pub fn matching<T: Described + Clone>(things: &[T], by: Option<&Matching>) -> Vec<T> {
    things
        .iter()
        .filter(|thing| matches(*thing, by))
        .cloned()
        .collect()
}
