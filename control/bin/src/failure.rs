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

pub fn no_leader() -> Status {
    failure(
        Code::Unavailable,
        "no control node is leading right now",
        "virtax.cluster.NoLeader",
        &virtax_cluster::proto::NoLeader {},
    )
}

pub fn refused<F: virtax_cluster::apply::Failure>(failure: &F) -> Status {
    self::failure(F::CLASS.code(), F::REASON, F::NAME, failure)
}
