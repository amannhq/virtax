use clap::{Args, Subcommand};
use virtax_control_api::registry::{self as api, create_request, update_request};
use virtax_machine::proto::{self as model, RegistryCredential};

use crate::Ran;
use crate::completion::{self, Thing};
use crate::cx::Cx;
use crate::failure::Failure;
use crate::json;
use crate::out::{Item, Table, View};
use crate::storage::{about, described, matching, named, redescribed, standard_input};
use crate::words::{self, Describe, Filter, Redescribe, SecretRef};

const CREDENTIAL: &str = "virtax.machine.RegistryCredential";

enum Password {
    Text(String),
    Secret(model::SecretRef),
}

#[derive(Args)]
pub struct PasswordFlags {
    #[arg(
        long,
        value_parser = words::secret,
        add = completion::secret_word(),
        help = "the secret that holds the password, STORE/SECRET"
    )]
    password: Option<SecretRef>,
    #[arg(long, help = "read the password from standard input")]
    password_stdin: bool,
}

impl PasswordFlags {
    fn given(self) -> Result<Option<Password>, Failure> {
        match (self.password, self.password_stdin) {
            (Some(_), true) => Err(Failure::invalid(
                "give --password or --password-stdin, not both",
            )),
            (Some(secret), false) => Ok(Some(Password::Secret(model::SecretRef {
                store: secret.store,
                name: secret.name,
            }))),
            (None, true) => Ok(Some(Password::Text(standard_input()?))),
            (None, false) => Ok(None),
        }
    }
}

fn credential_item(one: &RegistryCredential) -> View {
    let password = match &one.secret {
        Some(secret) => format!("from the secret {}/{}", secret.store, secret.name),
        None => "kept, never shown".to_owned(),
    };
    let mut fields = vec![
        ("ID", one.id.as_str().into()),
        ("Registry", one.registry.as_str().into()),
        ("User name", one.username.as_str().into()),
        ("Password", password.into()),
        ("Name", named(&one.name)),
    ];
    fields.extend(about(&one.labels, &one.tags));
    View::Item(Item { fields })
}

fn credential_table(credentials: &[RegistryCredential]) -> View {
    View::Table(Table {
        headings: vec!["ID", "REGISTRY", "USER", "NAME"],
        rows: credentials
            .iter()
            .map(|one| {
                vec![
                    one.id.as_str().into(),
                    one.registry.as_str().into(),
                    one.username.as_str().into(),
                    named(&one.name),
                ]
            })
            .collect(),
        empty: "No registry credentials.",
    })
}

#[derive(Args)]
pub struct CredentialCreate {
    #[arg(help = "the registry, as the names of its images begin, such as ghcr.io")]
    registry: String,
    #[arg(long, help = "the user to sign in as")]
    username: String,
    #[command(flatten)]
    password: PasswordFlags,
    #[command(flatten)]
    describe: Describe,
}

#[derive(Args)]
pub struct CredentialList {
    #[command(flatten)]
    filter: Filter,
    #[arg(long, help = "only those for this registry")]
    registry: Option<String>,
}

#[derive(Args)]
pub struct CredentialId {
    #[arg(help = "the credentials", add = completion::thing(Thing::RegistryCredential))]
    id: String,
}

#[derive(Args)]
pub struct CredentialUpdate {
    #[arg(help = "the credentials", add = completion::thing(Thing::RegistryCredential))]
    id: String,
    #[arg(long, help = "the user to sign in as from now on")]
    username: Option<String>,
    #[command(flatten)]
    password: PasswordFlags,
    #[command(flatten)]
    redescribe: Redescribe,
}

#[derive(Subcommand)]
pub enum RegistryCredentials {
    #[command(about = "Save a sign-in for a registry, to fetch its private images with")]
    Create(CredentialCreate),
    #[command(about = "Show registry credentials, without the password")]
    Get(CredentialId),
    #[command(about = "List registry credentials")]
    List(CredentialList),
    #[command(
        about = "Change the user name, the password, the name, the labels or the tags of registry credentials"
    )]
    Update(CredentialUpdate),
    #[command(about = "Remove registry credentials")]
    Remove(CredentialId),
}

impl RegistryCredentials {
    pub async fn run(self, cx: &mut Cx) -> Ran {
        let out = cx.out;
        match self {
            Self::Create(command) => {
                let password = match command.password.given()? {
                    Some(Password::Text(text)) => create_request::Password::Text(text),
                    Some(Password::Secret(secret)) => create_request::Password::Secret(secret),
                    None => {
                        return Err(Failure::invalid(
                            "give the password with --password or --password-stdin",
                        ));
                    }
                };
                let request = api::CreateRequest {
                    registry: command.registry,
                    username: command.username,
                    password: Some(password),
                    described: Some(described(command.describe)),
                };
                let control = &mut cx.control().await?.registry;
                let made = control.create(request).await?.into_inner();
                out.answer(json::of(&made, CREDENTIAL), credential_item(&made));
            }
            Self::Get(command) => {
                let control = &mut cx.control().await?.registry;
                let request = api::GetRequest {
                    credential: command.id,
                };
                let one = control.get(request).await?.into_inner();
                out.answer(json::of(&one, CREDENTIAL), credential_item(&one));
            }
            Self::List(command) => {
                let control = &mut cx.control().await?.registry;
                let request = api::ListRequest {
                    matching: Some(matching(command.filter)),
                    registry: command.registry,
                };
                let answer = control.list(request).await?.into_inner();
                out.answer(
                    json::of(&answer, "virtax.control.registry.ListAnswer"),
                    credential_table(&answer.credentials),
                );
            }
            Self::Update(command) => {
                let password = command.password.given()?.map(|given| match given {
                    Password::Text(text) => update_request::Password::Text(text),
                    Password::Secret(secret) => update_request::Password::Secret(secret),
                });
                let request = api::UpdateRequest {
                    credential: command.id,
                    username: command.username,
                    password,
                    described: Some(redescribed(command.redescribe)),
                };
                let control = &mut cx.control().await?.registry;
                let one = control.update(request).await?.into_inner();
                out.answer(json::of(&one, CREDENTIAL), credential_item(&one));
            }
            Self::Remove(command) => {
                let control = &mut cx.control().await?.registry;
                let request = api::RemoveRequest {
                    credential: command.id,
                };
                let answer = control.remove(request).await?.into_inner();
                out.answer(
                    json::of(&answer, "virtax.control.registry.RemoveAnswer"),
                    View::Text(format!(
                        "Removed the registry credentials {}.",
                        answer.removed
                    )),
                );
            }
        }
        Ok(0)
    }
}
