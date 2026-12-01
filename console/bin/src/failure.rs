use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Invalid,
    Forbidden,
    Missing,
    Conflict,
    Exhausted,
    Unavailable,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::Forbidden => "forbidden",
            Self::Missing => "missing",
            Self::Conflict => "conflict",
            Self::Exhausted => "exhausted",
            Self::Unavailable => "unavailable",
        }
    }

    pub fn status(self) -> StatusCode {
        match self {
            Self::Invalid => StatusCode::BAD_REQUEST,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::Missing => StatusCode::NOT_FOUND,
            Self::Conflict => StatusCode::CONFLICT,
            Self::Exhausted => StatusCode::TOO_MANY_REQUESTS,
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    pub fn of(code: tonic::Code) -> Self {
        match code {
            tonic::Code::InvalidArgument | tonic::Code::OutOfRange => Self::Invalid,
            tonic::Code::PermissionDenied | tonic::Code::Unauthenticated => Self::Forbidden,
            tonic::Code::NotFound => Self::Missing,
            tonic::Code::FailedPrecondition | tonic::Code::AlreadyExists | tonic::Code::Aborted => {
                Self::Conflict
            }
            tonic::Code::ResourceExhausted => Self::Exhausted,
            tonic::Code::Ok
            | tonic::Code::Cancelled
            | tonic::Code::Unknown
            | tonic::Code::DeadlineExceeded
            | tonic::Code::Unimplemented
            | tonic::Code::Internal
            | tonic::Code::Unavailable
            | tonic::Code::DataLoss => Self::Unavailable,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub class: Class,
    pub reason: String,
    pub details: Map<String, Value>,
}

impl Failure {
    pub fn new(class: Class, reason: impl Into<String>) -> Self {
        Self {
            class,
            reason: reason.into(),
            details: Map::new(),
        }
    }

    #[must_use]
    pub fn with(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.details.insert(name.to_owned(), value.into());
        self
    }

    pub fn unproven() -> Self {
        Self::new(Class::Forbidden, "the call does not prove who is calling")
    }

    pub fn no_such_attempt() -> Self {
        Self::new(
            Class::Missing,
            "no such sign-in is under way; it may have taken too long",
        )
    }

    pub fn to_json(&self) -> Value {
        let mut fields = Map::new();
        fields.insert("failure".to_owned(), self.class.name().into());
        fields.insert("reason".to_owned(), self.reason.clone().into());
        for (name, value) in &self.details {
            fields.entry(name.clone()).or_insert_with(|| value.clone());
        }
        Value::Object(fields)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.class.status(), Json(self.to_json())).into_response()
    }
}
