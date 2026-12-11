//! Host services and guest services, as the cluster's configuration sets them up: a caller only reads them.

use std::collections::BTreeMap;

use virtax_client::api::{guest_service as guest_api, host_service as host_api};
use virtax_cluster_proto as cluster;

use crate::Error;
use crate::client::Client;
use crate::machine::{EnvValue, SecretRef};
use crate::words::words;

words! {
    /// A moment a guest service can be told about.
    Hook, "hook" {
        /// Before the machine is captured; the capture waits a short while for the answer.
        BeforeCapture => "before-capture",
        /// After the machine has started from a point.
        AfterStartFromPoint => "after-start-from-point",
        /// After the machine has woken.
        AfterWake => "after-wake",
    }
}

impl Hook {
    fn from_wire(hook: cluster::Hook) -> Self {
        match hook {
            cluster::Hook::BeforeCapture => Self::BeforeCapture,
            cluster::Hook::AfterStartFromPoint => Self::AfterStartFromPoint,
            cluster::Hook::AfterWake => Self::AfterWake,
        }
    }
}

/// A gRPC server inside an oci machine; virtax carries its calls between the machine and its host, so it opens no
/// network port of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GuestService {
    /// Its name, as the configuration gives it.
    pub name: String,
    /// The image its program and its files come from.
    pub image: String,
    /// What init runs.
    pub command: Vec<String>,
    /// The moments it is told about.
    pub hooks: Vec<Hook>,
    /// A directory inside the machine where it may keep data, on the machine's boot disk.
    pub keeps: Option<String>,
}

impl GuestService {
    fn from_wire(service: cluster::GuestService) -> Self {
        Self {
            hooks: service.hooks().map(Hook::from_wire).collect(),
            name: service.name,
            image: service.image,
            command: service.command,
            keeps: service.keeps,
        }
    }
}

/// A program that runs on every worker, each worker with a copy of its own, which machines reach at one address.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct HostService {
    /// Its name, as the configuration gives it.
    pub name: String,
    /// The address machines reach it at, the same on every worker; no machine has it.
    pub at: String,
    /// The image it comes as.
    pub image: String,
    /// What it runs in place of what the image says; none when the image's.
    pub command: Vec<String>,
    /// Its arguments.
    pub args: Vec<String>,
    /// Whatever it is configured with, as JSON.
    pub config: Option<String>,
    /// What is set in its environment when it is started: text, or a secret's value.
    pub variables: BTreeMap<String, EnvValue>,
}

impl HostService {
    fn from_wire(service: cluster::HostService) -> Self {
        Self {
            name: service.name,
            at: service.at,
            image: service.image,
            command: service.command,
            args: service.args,
            config: service.config,
            variables: service
                .variables
                .into_iter()
                .filter_map(|(name, variable)| {
                    let value = match variable.value? {
                        cluster::host_service::variable::Value::Text(text) => EnvValue::Text(text),
                        cluster::host_service::variable::Value::Secret(secret) => {
                            EnvValue::Secret(SecretRef::new(secret.store, secret.name))
                        }
                    };
                    Some((name, value))
                })
                .collect(),
        }
    }
}

impl Client {
    /// The guest services a machine can be given.
    #[must_use]
    pub fn guest_services(&self) -> GuestServices {
        GuestServices {
            client: self.clone(),
        }
    }

    /// The host services in the cluster's configuration.
    #[must_use]
    pub fn host_services(&self) -> HostServices {
        HostServices {
            client: self.clone(),
        }
    }
}

/// The guest services a machine can be given: [`Client::guest_services`].
#[derive(Clone, Debug)]
pub struct GuestServices {
    client: Client,
}

impl GuestServices {
    /// One guest service.
    ///
    /// # Errors
    ///
    /// When the configuration has no guest service of this name, or the control API cannot answer.
    pub async fn get(&self, name: impl Into<String>) -> Result<GuestService, Error> {
        let request = guest_api::GetRequest {
            service: name.into(),
        };
        let service = self
            .client
            .services
            .guest_service
            .clone()
            .get(request)
            .await?;
        Ok(GuestService::from_wire(service.into_inner()))
    }

    /// Every guest service.
    ///
    /// # Errors
    ///
    /// When the control API cannot answer.
    pub async fn list(&self) -> Result<Vec<GuestService>, Error> {
        let list = self
            .client
            .services
            .guest_service
            .clone()
            .list(guest_api::ListRequest {})
            .await?;
        Ok(list
            .into_inner()
            .guest_services
            .into_iter()
            .map(GuestService::from_wire)
            .collect())
    }
}

/// The host services in the cluster's configuration: [`Client::host_services`].
#[derive(Clone, Debug)]
pub struct HostServices {
    client: Client,
}

impl HostServices {
    /// One host service.
    ///
    /// # Errors
    ///
    /// When the configuration has no host service of this name, or the control API cannot answer.
    pub async fn get(&self, name: impl Into<String>) -> Result<HostService, Error> {
        let request = host_api::GetRequest {
            service: name.into(),
        };
        let service = self
            .client
            .services
            .host_service
            .clone()
            .get(request)
            .await?;
        Ok(HostService::from_wire(service.into_inner()))
    }

    /// Every host service.
    ///
    /// # Errors
    ///
    /// When the control API cannot answer.
    pub async fn list(&self) -> Result<Vec<HostService>, Error> {
        let list = self
            .client
            .services
            .host_service
            .clone()
            .list(host_api::ListRequest {})
            .await?;
        Ok(list
            .into_inner()
            .host_services
            .into_iter()
            .map(HostService::from_wire)
            .collect())
    }
}
