use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::SystemTime;

use sha2::{Digest, Sha256};
use tonic::codegen::http;
use tower::{Layer, Service};
use virtax_cluster::proto::State;
use virtax_control_api::access::Unproven;

use crate::api::Api;
use crate::failure;

const OPEN: [&str; 6] = [
    "/virtax.control.cluster.Cluster/Leadership",
    "/virtax.control.access.Access/Provider",
    "/virtax.control.access.Access/Begin",
    "/virtax.control.access.Access/Finish",
    "/virtax.control.access.Access/Pair",
    "/virtax.control.access.Access/Paired",
];

pub const OPERATOR: &str = "operator";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum With {
    Session(Vec<u8>),
    Key(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub person: String,
    pub with: With,
}

pub fn hash(proof: &str) -> Vec<u8> {
    Sha256::digest(proof.as_bytes()).to_vec()
}

fn later(time: Option<&prost_types::Timestamp>, now: SystemTime) -> bool {
    time.is_none_or(|time| SystemTime::try_from(*time).is_ok_and(|time| time > now))
}

pub fn caller(state: &State, proof: Option<&str>) -> Option<Caller> {
    let now = SystemTime::now();
    let proof = proof?;
    let hashed = hash(proof);
    if let Some(session) = state
        .sessions
        .iter()
        .find(|session| session.hash == hashed && later(session.until.as_ref(), now))
    {
        return Some(Caller {
            person: session
                .person
                .as_ref()
                .map(|person| person.id.clone())
                .unwrap_or_default(),
            with: With::Session(hashed),
        });
    }
    state
        .keys
        .iter()
        .filter(|kept| kept.hash == hashed)
        .filter_map(|kept| kept.key.as_ref())
        .find(|key| later(key.expires.as_ref(), now))
        .map(|key| Caller {
            person: key.of.clone(),
            with: With::Key(key.id.clone()),
        })
}

pub fn unproven() -> tonic::Status {
    failure::failure(
        tonic::Code::PermissionDenied,
        "the call does not prove who is calling",
        "virtax.control.access.Unproven",
        &Unproven {},
    )
}

pub fn of<T>(request: &tonic::Request<T>) -> Result<Caller, tonic::Status> {
    request
        .extensions()
        .get::<Caller>()
        .cloned()
        .ok_or_else(unproven)
}

#[derive(Clone)]
pub struct Gate {
    api: Api,
}

impl Gate {
    pub fn new(api: Api) -> Self {
        Self { api }
    }
}

impl<S> Layer<S> for Gate {
    type Service = Gated<S>;

    fn layer(&self, inner: S) -> Gated<S> {
        Gated {
            inner,
            gate: self.clone(),
        }
    }
}

#[derive(Clone)]
pub struct Gated<S> {
    inner: S,
    gate: Gate,
}

impl<S: tonic::server::NamedService> tonic::server::NamedService for Gated<S> {
    const NAME: &'static str = S::NAME;
}

type Answer<R, E> = Pin<Box<dyn Future<Output = Result<R, E>> + Send>>;

impl<S, B, ResBody> Service<http::Request<B>> for Gated<S>
where
    S: Service<http::Request<B>, Response = http::Response<ResBody>> + Clone + Send + 'static,
    S::Future: Send + 'static,
    B: Send + 'static,
    ResBody: From<tonic::body::Body> + Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Answer<S::Response, S::Error>;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, mut request: http::Request<B>) -> Self::Future {
        let open = OPEN.contains(&request.uri().path());
        let proof = request
            .headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .filter(|proof| !proof.is_empty())
            .map(str::to_owned);
        let found = caller(&self.gate.api.state(), proof.as_deref());
        match found {
            Some(caller) => {
                request.extensions_mut().insert(caller);
                request
                    .extensions_mut()
                    .insert(virtax_program::telemetry::grpc::TrustedTrace);
            }
            None if open => {}
            None => {
                virtax_program::telemetry::grpc::record_server_metrics(
                    virtax_program::telemetry::grpc::Rpc::recognise(
                        virtax_control_api::METHODS,
                        request.uri().path(),
                    ),
                    tonic::Code::PermissionDenied as i32,
                    0.0,
                );
                let refused = unproven().into_http().map(ResBody::from);
                return Box::pin(async move { Ok(refused) });
            }
        }
        let mut inner = self.inner.clone();
        std::mem::swap(&mut inner, &mut self.inner);
        Box::pin(inner.call(request))
    }
}
