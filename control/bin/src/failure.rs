use prost::Message;
use tonic::{Code, Status};

#[derive(Clone, PartialEq, Message)]
struct Any {
    #[prost(string, tag = "1")]
    type_url: String,
    #[prost(bytes = "vec", tag = "2")]
    value: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
struct RpcStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
    #[prost(message, repeated, tag = "3")]
    details: Vec<Any>,
}

pub fn encoded(code: Code, reason: &str, name: &str, detail: Vec<u8>) -> Status {
    let details = RpcStatus {
        code: code as i32,
        message: reason.to_owned(),
        details: vec![Any {
            type_url: format!("type.googleapis.com/{name}"),
            value: detail,
        }],
    }
    .encode_to_vec();
    Status::with_details(code, reason, details.into())
}

pub fn failure(code: Code, reason: &str, name: &str, detail: &impl Message) -> Status {
    encoded(code, reason, name, detail.encode_to_vec())
}

/// The refusal of a request that leaves out `field`, a field its operation
/// does not mark optional: it is never read as its default.
pub fn not_given(field: &str) -> Status {
    failure(
        Code::InvalidArgument,
        &format!("the request leaves out {field}"),
        "virtax.NotGiven",
        &virtax_machine::refused::NotGiven {
            field: field.to_owned(),
        },
    )
}

/// `value`, or the refusal of a request that leaves out `field`.
pub fn given<T>(value: Option<T>, field: &str) -> Result<T, Status> {
    value.ok_or_else(|| not_given(field))
}

pub fn no_leader() -> Status {
    failure(
        Code::Unavailable,
        "no control node is leading right now",
        "virtax.cluster.NoLeader",
        &virtax_cluster::proto::NoLeader {},
    )
}

pub fn outcome_unknown(why: &str) -> Status {
    failure(
        Code::Unavailable,
        "the change may or may not have been made: ask again before trying again",
        "virtax.cluster.OutcomeUnknown",
        &virtax_cluster::proto::OutcomeUnknown {
            why: why.to_owned(),
        },
    )
}

pub fn not_proposed(error: &virtax_cluster::NotProposed) -> Status {
    match error {
        virtax_cluster::NotProposed::NoLeader => no_leader(),
        virtax_cluster::NotProposed::Unknown(why) => outcome_unknown(why),
        virtax_cluster::NotProposed::TooLarge { size, most } => failure(
            Code::InvalidArgument,
            "the change is larger than the cluster takes in one change",
            "virtax.cluster.ChangeTooLarge",
            &virtax_cluster::proto::ChangeTooLarge {
                size: u64::try_from(*size).unwrap_or(u64::MAX),
                most: u64::try_from(*most).unwrap_or(u64::MAX),
            },
        ),
    }
}

pub fn refused<F: virtax_cluster::apply::Failure>(failure: &F) -> Status {
    self::failure(F::CLASS.code(), F::REASON, F::NAME, failure)
}

fn decoded(status: &Status) -> Option<RpcStatus> {
    RpcStatus::decode(status.details()).ok()
}

/// The cluster's refusal as the caller is answered it, the same whether it
/// was found before proposing or by applying the change.
pub fn of_refusal(refusal: virtax_cluster::apply::Refusal) -> Status {
    encoded(
        Code::from_i32(refusal.code),
        &refusal.reason,
        &refusal.detail_type,
        refusal.detail,
    )
}

pub fn detail_name(status: &Status) -> Option<String> {
    let decoded = decoded(status)?;
    let detail = decoded.details.first()?;
    detail
        .type_url
        .strip_prefix("type.googleapis.com/")
        .map(str::to_owned)
}

/// The detail `status` carries, when it is a `T`.
pub fn detail_of<T: virtax_cluster::apply::Named + Default>(status: &Status) -> Option<T> {
    let detail = decoded(status)?.details.into_iter().next()?;
    (detail.type_url.strip_prefix("type.googleapis.com/") == Some(T::NAME))
        .then(|| T::decode(detail.value.as_slice()).ok())
        .flatten()
}

pub fn renamed(status: &Status, name: &str) -> Status {
    let detail = decoded(status)
        .and_then(|decoded| decoded.details.into_iter().next())
        .map(|detail| detail.value)
        .unwrap_or_default();
    encoded(status.code(), status.message(), name, detail)
}
