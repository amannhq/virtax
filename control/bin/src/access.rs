use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use tokio::sync::watch;
use tonic::{Code, Request, Response, Status};
use virtax_cluster::proto::{
    ApiKey, CreateKey, Person, RevokeKey, Revoked, SignOut, SignedOut, StartSession, Started,
    UpdateKey, change::Change,
};
use virtax_control_api::access::access_server::Access as Service;
use virtax_control_api::access::{
    ApproveAnswer, ApproveRequest, BeginAnswer, BeginRequest, CreateKeyAnswer, CreateKeyRequest,
    FinishRequest, GetKeyRequest, ListKeysAnswer, ListKeysRequest, MeAnswer, MeRequest,
    NeedsPerson, NoProvider, NoSuchKey, NoSuchPairing, PairAnswer, PairRequest, PairedRequest,
    PairingAnswer, PairingRequest, ProviderAnswer, ProviderRequest, RevokeKeyAnswer,
    RevokeKeyRequest, Session, SignOutAnswer, SignOutRequest, UpdateKeyRequest, me_answer,
};

use crate::api::{Api, new_id, now};
use crate::failure;
use crate::gate::{self, Caller, With};
use crate::things::matches;

const PAIRING_LASTS: Duration = Duration::from_secs(600);

pub fn needs_person() -> Status {
    failure::failure(
        Code::PermissionDenied,
        "only a person who is signed in can do this, not an API key",
        "virtax.control.access.NeedsPerson",
        &NeedsPerson {},
    )
}

fn no_provider() -> Status {
    failure::failure(
        Code::Unavailable,
        "the configuration names no provider to sign in with",
        "virtax.control.access.NoProvider",
        &NoProvider {},
    )
}

fn no_such_pairing() -> Status {
    failure::failure(
        Code::NotFound,
        "no program is waiting with this code; it may have taken too long",
        "virtax.control.access.NoSuchPairing",
        &NoSuchPairing {},
    )
}

fn no_such_key(key: &str) -> Status {
    failure::failure(
        Code::NotFound,
        "no such API key",
        "virtax.control.access.NoSuchKey",
        &NoSuchKey {
            key: key.to_owned(),
        },
    )
}

fn secret(kind: &str) -> String {
    let id = new_id(kind);
    format!("{id}{}", &new_id("")[1..])
}

fn person_caller(caller: &Caller) -> Result<&str, Status> {
    match caller.with {
        With::Session(_) => Ok(&caller.person),
        With::Key(_) => Err(needs_person()),
    }
}

#[derive(Debug, Clone)]
enum Waiting {
    Asked,
    Approved(Session),
    Taken,
}

#[derive(Debug, Clone)]
struct Pairing {
    code: String,
    what: Option<String>,
    since: SystemTime,
    state: watch::Sender<Waiting>,
}

#[derive(Clone, Default)]
pub struct Pairings(Arc<Mutex<BTreeMap<String, Pairing>>>);

impl Pairings {
    fn by_code(&self, code: &str) -> Option<(String, Pairing)> {
        let pairings = self.0.lock().ok()?;
        pairings
            .iter()
            .find(|(_, pairing)| {
                pairing.code == code
                    && matches!(*pairing.state.borrow(), Waiting::Asked)
                    && pairing.since.elapsed().is_ok_and(|age| age < PAIRING_LASTS)
            })
            .map(|(id, pairing)| (id.clone(), pairing.clone()))
    }
}

fn person_of(api: &Api, id: &str) -> Person {
    api.state()
        .sessions
        .iter()
        .rev()
        .filter_map(|session| session.person.as_ref())
        .find(|person| person.id == id)
        .cloned()
        .unwrap_or_else(|| Person {
            id: id.to_owned(),
            email: String::new(),
            name: None,
        })
}

impl Api {
    pub async fn sign_in(&self, person: Person) -> Result<Session, Status> {
        let token = secret("vxs");
        let lasts = Duration::from_secs(self.cluster.common().sessions_last.0);
        let until = prost_types::Timestamp::from(SystemTime::now() + lasts);
        let started: Started = self
            .propose(Change::StartSession(StartSession {
                person: Some(person),
                hash: gate::hash(&token),
                until: Some(until),
            }))
            .await?;
        Ok(Session {
            token,
            person: started.person,
            until: started.until,
        })
    }

    fn key(&self, person: &str, id: &str) -> Result<ApiKey, Status> {
        self.state()
            .keys
            .into_iter()
            .filter_map(|kept| kept.key)
            .find(|key| key.id == id && key.of == person)
            .ok_or_else(|| no_such_key(id))
    }
}

#[tonic::async_trait]
impl Service for Api {
    async fn provider(
        &self,
        _request: Request<ProviderRequest>,
    ) -> Result<Response<ProviderAnswer>, Status> {
        self.cluster
            .common()
            .sign_in
            .as_ref()
            .map(|provider| {
                Response::new(ProviderAnswer {
                    issuer: provider.issuer.clone(),
                })
            })
            .ok_or_else(no_provider)
    }

    async fn begin(
        &self,
        _request: Request<BeginRequest>,
    ) -> Result<Response<BeginAnswer>, Status> {
        let provider = self
            .cluster
            .common()
            .sign_in
            .clone()
            .ok_or_else(no_provider)?;
        self.signing
            .begin(&provider)
            .await
            .map(|(attempt, at)| Response::new(BeginAnswer { attempt, at }))
    }

    async fn finish(&self, request: Request<FinishRequest>) -> Result<Response<Session>, Status> {
        let provider = self
            .cluster
            .common()
            .sign_in
            .clone()
            .ok_or_else(no_provider)?;
        let request = request.into_inner();
        let person = self
            .signing
            .finish(&provider, &request.attempt, &request.answer)
            .await?;
        self.sign_in(person).await.map(Response::new)
    }

    async fn pair(&self, request: Request<PairRequest>) -> Result<Response<PairAnswer>, Status> {
        let provider = self.cluster.common().sign_in.clone();
        let open = self.open;
        let console = match (provider, open) {
            (Some(provider), _) => provider.console,
            (None, true) => String::new(),
            (None, false) => return Err(no_provider()),
        };
        let pairing = new_id("pairing");
        let code = new_id("")[1..9].to_uppercase();
        let at = format!("{}/approve?code={code}", console.trim_end_matches('/'));
        let (state, _) = watch::channel(Waiting::Asked);
        if let Ok(mut pairings) = self.pairings.0.lock() {
            pairings
                .retain(|_, pairing| pairing.since.elapsed().is_ok_and(|age| age < PAIRING_LASTS));
            pairings.insert(
                pairing.clone(),
                Pairing {
                    code: code.clone(),
                    what: request.into_inner().what,
                    since: SystemTime::now(),
                    state,
                },
            );
        }
        Ok(Response::new(PairAnswer { pairing, code, at }))
    }

    async fn pairing(
        &self,
        request: Request<PairingRequest>,
    ) -> Result<Response<PairingAnswer>, Status> {
        person_caller(&gate::of(&request)?)?;
        let (_, pairing) = self
            .pairings
            .by_code(&request.into_inner().code)
            .ok_or_else(no_such_pairing)?;
        Ok(Response::new(PairingAnswer {
            what: pairing.what,
            since: Some(prost_types::Timestamp::from(pairing.since)),
        }))
    }

    async fn approve(
        &self,
        request: Request<ApproveRequest>,
    ) -> Result<Response<ApproveAnswer>, Status> {
        let caller = gate::of(&request)?;
        let person = person_caller(&caller)?.to_owned();
        let (_, pairing) = self
            .pairings
            .by_code(&request.into_inner().code)
            .ok_or_else(no_such_pairing)?;
        let session = self.sign_in(person_of(self, &person)).await?;
        pairing.state.send_replace(Waiting::Approved(session));
        Ok(Response::new(ApproveAnswer { approved: person }))
    }

    async fn paired(&self, request: Request<PairedRequest>) -> Result<Response<Session>, Status> {
        let id = request.into_inner().pairing;
        let mut waiting = self
            .pairings
            .0
            .lock()
            .ok()
            .and_then(|pairings| pairings.get(&id).map(|pairing| pairing.state.subscribe()))
            .ok_or_else(no_such_pairing)?;
        let found = tokio::time::timeout(PAIRING_LASTS, async {
            loop {
                let now = waiting.borrow_and_update().clone();
                match now {
                    Waiting::Approved(session) => return Some(session),
                    Waiting::Taken => return None,
                    Waiting::Asked => {}
                }
                if waiting.changed().await.is_err() {
                    return None;
                }
            }
        })
        .await
        .ok()
        .flatten()
        .ok_or_else(no_such_pairing)?;
        if let Ok(mut pairings) = self.pairings.0.lock()
            && let Some(pairing) = pairings.remove(&id)
        {
            pairing.state.send_replace(Waiting::Taken);
        }
        Ok(Response::new(found))
    }

    async fn me(&self, request: Request<MeRequest>) -> Result<Response<MeAnswer>, Status> {
        let caller = gate::of(&request)?;
        Ok(Response::new(MeAnswer {
            person: Some(person_of(self, &caller.person)),
            with: Some(match caller.with {
                With::Session(_) => me_answer::With::Session(true),
                With::Key(key) => me_answer::With::Key(key),
            }),
        }))
    }

    async fn sign_out(
        &self,
        request: Request<SignOutRequest>,
    ) -> Result<Response<SignOutAnswer>, Status> {
        let caller = gate::of(&request)?;
        let With::Session(hash) = caller.with else {
            return Err(needs_person());
        };
        let signed_out: SignedOut = self
            .propose(Change::SignOut(SignOut {
                person: caller.person,
                hash,
            }))
            .await?;
        Ok(Response::new(SignOutAnswer {
            signed_out: signed_out.signed_out,
        }))
    }

    async fn create_key(
        &self,
        request: Request<CreateKeyRequest>,
    ) -> Result<Response<CreateKeyAnswer>, Status> {
        let caller = gate::of(&request)?;
        let person = person_caller(&caller)?.to_owned();
        let request = request.into_inner();
        let secret = secret("vxk");
        let key: ApiKey = self
            .propose(Change::CreateKey(CreateKey {
                id: new_id("key"),
                of: person,
                made: Some(now()),
                expires: request.expires,
                described: request.described,
                hash: gate::hash(&secret),
            }))
            .await?;
        Ok(Response::new(CreateKeyAnswer {
            key: Some(key),
            secret,
        }))
    }

    async fn get_key(&self, request: Request<GetKeyRequest>) -> Result<Response<ApiKey>, Status> {
        let caller = gate::of(&request)?;
        self.key(&caller.person, &request.into_inner().key)
            .map(Response::new)
    }

    async fn list_keys(
        &self,
        request: Request<ListKeysRequest>,
    ) -> Result<Response<ListKeysAnswer>, Status> {
        let caller = gate::of(&request)?;
        let matching = request.into_inner().matching;
        let keys = self
            .state()
            .keys
            .into_iter()
            .filter_map(|kept| kept.key)
            .filter(|key| key.of == caller.person)
            .filter(|key| matches(key, matching.as_ref()))
            .collect();
        Ok(Response::new(ListKeysAnswer { keys }))
    }

    async fn update_key(
        &self,
        request: Request<UpdateKeyRequest>,
    ) -> Result<Response<ApiKey>, Status> {
        let caller = gate::of(&request)?;
        let person = person_caller(&caller)?.to_owned();
        let request = request.into_inner();
        self.propose(Change::UpdateKey(UpdateKey {
            key: request.key,
            of: person,
            described: request.described,
        }))
        .await
        .map(Response::new)
    }

    async fn revoke_key(
        &self,
        request: Request<RevokeKeyRequest>,
    ) -> Result<Response<RevokeKeyAnswer>, Status> {
        let caller = gate::of(&request)?;
        let person = person_caller(&caller)?.to_owned();
        let revoked: Revoked = self
            .propose(Change::RevokeKey(RevokeKey {
                key: request.into_inner().key,
                of: person,
            }))
            .await?;
        Ok(Response::new(RevokeKeyAnswer {
            revoked: revoked.revoked,
        }))
    }
}
