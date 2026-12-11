//! Signing in and API keys: who calls, and what proves it.

use std::collections::BTreeMap;
use std::time::SystemTime;

use virtax_client::api::access as api;
use virtax_cluster_proto as cluster;

use crate::Error;
use crate::client::{ApiKey, Client, SessionToken};
use crate::ids::{AttemptId, KeyId, PairingId, PersonId};
use crate::wire::{self, Describing, Matching, describing, matching, sends};

/// Someone the provider vouches for, as the provider describes them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Person {
    /// The provider's own lasting name for them.
    pub id: PersonId,
    /// Their address.
    pub email: String,
    /// Their name, when the provider gives one.
    pub name: Option<String>,
}

impl Person {
    fn from_wire(person: Option<cluster::Person>) -> Result<Self, Error> {
        let person = person.ok_or_else(|| wire::left_out("person"))?;
        Ok(Self {
            id: person.id.into(),
            email: person.email,
            name: person.name,
        })
    }
}

/// A signed-in person's session: the token that proves them on each call, who they are, and when it ends by itself.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Session {
    /// The token; whoever holds it is that person. Its [`Debug`] never shows it.
    pub token: SessionToken,
    /// Who signed in.
    pub person: Person,
    /// When the session ends by itself.
    pub until: Option<SystemTime>,
}

impl Session {
    fn from_wire(session: api::Session) -> Result<Self, Error> {
        Ok(Self {
            token: secret(&session.token)?,
            person: Person::from_wire(session.person)?,
            until: wire::time(session.until.as_ref()),
        })
    }
}

fn secret<T: std::str::FromStr<Err = crate::NotASecret>>(text: &str) -> Result<T, Error> {
    text.parse().map_err(|refused: crate::NotASecret| {
        Error::Transport(crate::Transport::Broken {
            source: Box::new(refused),
        })
    })
}

/// An API key's record: whose it is, and when it was made, expires and was last used. Its secret is an [`ApiKey`],
/// shown once, when the key is made.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Key {
    /// Its id.
    pub id: KeyId,
    /// The person who made it: the key may do what that person may.
    pub of: PersonId,
    /// When it was made.
    pub made: Option<SystemTime>,
    /// When it stops working by itself; never, when none.
    pub expires: Option<SystemTime>,
    /// When a call last carried it.
    pub used: Option<SystemTime>,
    /// Its name; empty when it was given none.
    pub name: String,
    /// Its labels.
    pub labels: BTreeMap<String, String>,
    /// Its tags.
    pub tags: Vec<String>,
}

impl Key {
    fn from_wire(key: cluster::ApiKey) -> Self {
        Self {
            id: key.id.into(),
            of: key.of.into(),
            made: wire::time(key.made.as_ref()),
            expires: wire::time(key.expires.as_ref()),
            used: wire::time(key.used.as_ref()),
            name: key.name,
            labels: wire::labels(key.labels),
            tags: key.tags,
        }
    }
}

/// What proved a call: a signed-in person's session, or one of their API keys.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum With {
    /// A session.
    Session,
    /// This API key.
    Key(KeyId),
}

/// Who is calling, and what proved it: [`Access::me`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Me {
    /// The person.
    pub person: Person,
    /// What proved the call.
    pub with: With,
}

/// A sign-in at a browser that has begun: [`Access::begin`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Begin {
    /// The sign-in, to finish it with.
    pub attempt: AttemptId,
    /// Where the browser goes to sign in with the provider.
    pub at: String,
}

/// A program waiting to be paired: [`Access::pair`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Pair {
    /// What the program waits with: [`Access::paired`].
    pub pairing: PairingId,
    /// The code the program shows its person, short enough to read and compare.
    pub code: String,
    /// The address in the console where a person approves it.
    pub at: String,
}

/// What waits with a code, for a person to read before they approve it: [`Access::pairing`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Pairing {
    /// What is asking, as it said.
    pub what: Option<String>,
    /// Since when it waits.
    pub since: Option<SystemTime>,
}

impl Client {
    /// Signing in, and the API keys of the person calling.
    #[must_use]
    pub fn access(&self) -> Access {
        Access {
            client: self.clone(),
        }
    }
}

/// Signing in, and API keys: [`Client::access`].
#[derive(Clone, Debug)]
pub struct Access {
    client: Client,
}

impl Access {
    fn service(
        &self,
    ) -> virtax_client::api::access::access_client::AccessClient<virtax_client::Link> {
        self.client.services.access.clone()
    }

    /// The provider people sign in with, by its address.
    ///
    /// # Errors
    ///
    /// [`Unavailable::NoProvider`](crate::Unavailable::NoProvider) when the configuration names none.
    pub async fn provider(&self) -> Result<String, Error> {
        Ok(self
            .service()
            .provider(api::ProviderRequest {})
            .await?
            .into_inner()
            .issuer)
    }

    /// Starts a sign-in for a person at a browser: where the browser goes to sign in with the provider.
    ///
    /// # Errors
    ///
    /// [`Unavailable::NoProvider`](crate::Unavailable::NoProvider) when the configuration names none.
    pub async fn begin(&self) -> Result<Begin, Error> {
        let begun = self
            .service()
            .begin(api::BeginRequest {})
            .await?
            .into_inner();
        Ok(Begin {
            attempt: begun.attempt.into(),
            at: begun.at,
        })
    }

    /// A new session of the person the provider vouches for in `answer`, the address the provider sent the browser
    /// back to, whole. A sign-in is finished once.
    ///
    /// # Errors
    ///
    /// [`Missing::NoSuchAttempt`](crate::Missing::NoSuchAttempt), [`Invalid::Refused`](crate::Invalid::Refused) and
    /// [`Forbidden::NotAdmitted`](crate::Forbidden::NotAdmitted).
    pub async fn finish(
        &self,
        attempt: impl Into<AttemptId>,
        answer: impl Into<String>,
    ) -> Result<Session, Error> {
        let request = api::FinishRequest {
            attempt: attempt.into().into(),
            answer: answer.into(),
        };
        Session::from_wire(self.service().finish(request).await?.into_inner())
    }

    /// Starts signing in a program that has no browser of its own: it shows its person the code and where the
    /// console is, and waits with [`Access::paired`]. `what` says what is asking, for the person to read.
    ///
    /// # Errors
    ///
    /// [`Unavailable::NoProvider`](crate::Unavailable::NoProvider) when the configuration names none.
    pub async fn pair(&self, what: Option<String>) -> Result<Pair, Error> {
        let pair = self
            .service()
            .pair(api::PairRequest { what })
            .await?
            .into_inner();
        Ok(Pair {
            pairing: pair.pairing.into(),
            code: pair.code,
            at: pair.at,
        })
    }

    /// What waits with this code, and since when.
    ///
    /// # Errors
    ///
    /// [`Missing::NoSuchPairing`](crate::Missing::NoSuchPairing), and
    /// [`Forbidden::NeedsPerson`](crate::Forbidden::NeedsPerson) with an API key.
    pub async fn pairing(&self, code: impl Into<String>) -> Result<Pairing, Error> {
        let request = api::PairingRequest { code: code.into() };
        let waiting = self.service().pairing(request).await?.into_inner();
        Ok(Pairing {
            what: waiting.what,
            since: wire::time(waiting.since.as_ref()),
        })
    }

    /// The person signed in says the program showing this code is theirs. Answers who approved it.
    ///
    /// # Errors
    ///
    /// [`Missing::NoSuchPairing`](crate::Missing::NoSuchPairing), and
    /// [`Forbidden::NeedsPerson`](crate::Forbidden::NeedsPerson) with an API key.
    pub async fn approve(&self, code: impl Into<String>) -> Result<PersonId, Error> {
        let request = api::ApproveRequest { code: code.into() };
        Ok(self
            .service()
            .approve(request)
            .await?
            .into_inner()
            .approved
            .into())
    }

    /// Answers once the pairing is approved, with a new session of the person who approved it; it answers once.
    ///
    /// # Errors
    ///
    /// [`Missing::NoSuchPairing`](crate::Missing::NoSuchPairing) when nothing waits with it any more.
    pub async fn paired(&self, pairing: impl Into<PairingId>) -> Result<Session, Error> {
        let request = api::PairedRequest {
            pairing: pairing.into().into(),
        };
        Session::from_wire(self.service().paired(request).await?.into_inner())
    }

    /// Who is calling, and what proved it.
    ///
    /// # Errors
    ///
    /// [`Forbidden::Unproven`](crate::Forbidden::Unproven) when nothing proves the call.
    pub async fn me(&self) -> Result<Me, Error> {
        let me = self.service().me(api::MeRequest {}).await?.into_inner();
        Ok(Me {
            person: Person::from_wire(me.person)?,
            with: match me.with.ok_or_else(|| wire::left_out("with"))? {
                api::me_answer::With::Session(_) => With::Session,
                api::me_answer::With::Key(key) => With::Key(key.into()),
            },
        })
    }

    /// Ends the session this call carries. Answers whose session it was.
    ///
    /// # Errors
    ///
    /// [`Forbidden::NeedsPerson`](crate::Forbidden::NeedsPerson) with an API key.
    pub async fn sign_out(&self) -> Result<PersonId, Error> {
        Ok(self
            .service()
            .sign_out(api::SignOutRequest {})
            .await?
            .into_inner()
            .signed_out
            .into())
    }

    /// Makes a new API key of the person calling; its secret is answered this once. A key cannot make a key.
    pub fn create_key(&self) -> CreateKey {
        CreateKey {
            client: self.client.clone(),
            expires: None,
            described: Describing::default(),
        }
    }

    /// One of the caller's own API keys.
    ///
    /// # Errors
    ///
    /// [`Missing::NoSuchKey`](crate::Missing::NoSuchKey) when there is none of this id.
    pub async fn get_key(&self, key: impl Into<KeyId>) -> Result<Key, Error> {
        let request = api::GetKeyRequest {
            key: key.into().into(),
        };
        Ok(Key::from_wire(
            self.service().get_key(request).await?.into_inner(),
        ))
    }

    /// The API keys of the person calling, or fewer when the list is narrowed.
    pub fn list_keys(&self) -> ListKeys {
        ListKeys {
            client: self.client.clone(),
            matching: Matching::default(),
        }
    }

    /// Changes a key's name, labels or tags.
    pub fn update_key(&self, key: impl Into<KeyId>) -> UpdateKey {
        UpdateKey {
            client: self.client.clone(),
            key: key.into(),
            described: Describing::default(),
        }
    }

    /// The key stops working, from this moment on. Answers the key revoked.
    ///
    /// # Errors
    ///
    /// [`Missing::NoSuchKey`](crate::Missing::NoSuchKey), and
    /// [`Forbidden::NeedsPerson`](crate::Forbidden::NeedsPerson) with an API key.
    pub async fn revoke_key(&self, key: impl Into<KeyId>) -> Result<KeyId, Error> {
        let request = api::RevokeKeyRequest {
            key: key.into().into(),
        };
        Ok(self
            .service()
            .revoke_key(request)
            .await?
            .into_inner()
            .revoked
            .into())
    }
}

/// Makes an API key: [`Access::create_key`]. Awaited, it answers the key and its secret, shown this once.
#[derive(Clone, Debug)]
#[must_use = "no key is made until this is awaited"]
pub struct CreateKey {
    client: Client,
    expires: Option<SystemTime>,
    described: Describing,
}

impl CreateKey {
    /// It stops working by itself at this time; never, unless given.
    pub fn expires(mut self, at: SystemTime) -> Self {
        self.expires = Some(at);
        self
    }

    describing!();
}

sends!(CreateKey => (Key, ApiKey), |this| {
    let request = api::CreateKeyRequest {
        expires: this.expires.map(prost_types::Timestamp::from),
        described: this.described.wire(),
    };
    let made = this.client.services.access.clone().create_key(request).await?.into_inner();
    let key = made.key.ok_or_else(|| wire::left_out("key"))?;
    Ok((Key::from_wire(key), secret(&made.secret)?))
});

/// Lists the caller's API keys: narrow it with its methods, then `.await` it.
#[derive(Debug)]
#[must_use = "a list is asked for only when it is awaited"]
pub struct ListKeys {
    client: Client,
    matching: Matching,
}

impl ListKeys {
    matching!();
}

sends!(ListKeys => Vec<Key>, |this| {
    let request = api::ListKeysRequest {
        matching: this.matching.wire(),
    };
    let list = this.client.services.access.clone().list_keys(request).await?.into_inner();
    Ok(list.keys.into_iter().map(Key::from_wire).collect())
});

/// Changes an API key's name, labels or tags: [`Access::update_key`].
#[derive(Clone, Debug)]
#[must_use = "nothing changes until this is awaited"]
pub struct UpdateKey {
    client: Client,
    key: KeyId,
    described: Describing,
}

impl UpdateKey {
    describing!();
}

sends!(UpdateKey => Key, |this| {
    let request = api::UpdateKeyRequest {
        key: this.key.into(),
        described: this.described.wire(),
    };
    Ok(Key::from_wire(this.client.services.access.clone().update_key(request).await?.into_inner()))
});
