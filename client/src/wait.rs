use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use base64::Engine;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use bytes::{Bytes, BytesMut};
use http_body::{Body as HttpBody, Frame};
use http_body_util::Full;
use tokio::sync::watch;
use tokio::time::Instant;
use tonic::body::Body;
use tonic::codegen::StdError;
use tonic::codegen::http::{HeaderMap, Request, Response, request};

pub const LEADER_WAIT: Duration = Duration::from_secs(10);
const FIRST_PAUSE: Duration = Duration::from_millis(200);
const LONGEST_PAUSE: Duration = Duration::from_secs(1);
const KEPT: usize = 4 << 20;
const NO_LEADER: &str = "virtax.cluster.NoLeader";
const UNAVAILABLE: &str = "14";

#[derive(Debug)]
pub struct Waits {
    calls: Mutex<usize>,
    waiting: watch::Sender<bool>,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            calls: Mutex::new(0),
            waiting: watch::channel(false).0,
        }
    }
}

impl Waits {
    pub fn watch(&self) -> watch::Receiver<bool> {
        self.waiting.subscribe()
    }

    fn change(&self, by: impl FnOnce(usize) -> usize) {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        *calls = by(*calls);
        self.waiting.send_replace(*calls > 0);
    }
}

struct Waiting<'a>(Option<&'a Waits>);

impl<'a> Waiting<'a> {
    fn start(&mut self, waits: &'a Waits) {
        if self.0.is_none() {
            waits.change(|calls| calls + 1);
            self.0 = Some(waits);
        }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if let Some(waits) = self.0 {
            waits.change(|calls| calls.saturating_sub(1));
        }
    }
}

#[derive(Default)]
struct Recording {
    data: BytesMut,
    ended: bool,
    too_long: bool,
}

struct Recorded {
    inner: Body,
    into: Arc<Mutex<Recording>>,
}

impl HttpBody for Recorded {
    type Data = Bytes;
    type Error = tonic::Status;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let polled = Pin::new(&mut self.inner).poll_frame(cx);
        let mut recording = self.into.lock().unwrap_or_else(PoisonError::into_inner);
        match &polled {
            Poll::Ready(Some(Ok(frame))) => match frame.data_ref() {
                Some(data) if recording.data.len() + data.len() <= KEPT => {
                    recording.data.extend_from_slice(data);
                }
                Some(_) => recording.too_long = true,
                None => {}
            },
            Poll::Ready(None) => recording.ended = true,
            Poll::Ready(Some(Err(_))) | Poll::Pending => {}
        }
        if self.inner.is_end_stream() {
            recording.ended = true;
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        let ended = self.inner.is_end_stream();
        if ended {
            self.into
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .ended = true;
        }
        ended
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

fn copied(parts: &request::Parts) -> request::Parts {
    let (mut copy, ()) = Request::new(()).into_parts();
    copy.method = parts.method.clone();
    copy.uri = parts.uri.clone();
    copy.version = parts.version;
    copy.headers = parts.headers.clone();
    copy.extensions = parts.extensions.clone();
    copy
}

#[derive(Clone, PartialEq, prost::Message)]
struct Any {
    #[prost(string, tag = "1")]
    type_url: String,
}

#[derive(Clone, PartialEq, prost::Message)]
struct RpcStatus {
    #[prost(message, repeated, tag = "3")]
    details: Vec<Any>,
}

const INDIFFERENT: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

pub fn no_leader(headers: &HeaderMap) -> bool {
    let unavailable = headers
        .get("grpc-status")
        .is_some_and(|status| status.as_bytes() == UNAVAILABLE.as_bytes());
    let detail = headers
        .get("grpc-status-details-bin")
        .and_then(|value| INDIFFERENT.decode(value.as_bytes()).ok())
        .and_then(|bytes| <RpcStatus as prost::Message>::decode(bytes.as_slice()).ok());
    unavailable
        && detail.is_some_and(|status| {
            status
                .details
                .iter()
                .any(|any| any.type_url.rsplit('/').next() == Some(NO_LEADER))
        })
}

pub async fn through<F, Fut>(
    waits: &Waits,
    request: Request<Body>,
    mut send: F,
) -> Result<Response<Body>, StdError>
where
    F: FnMut(Request<Body>) -> Fut,
    Fut: Future<Output = Result<Response<Body>, StdError>>,
{
    let (parts, mut body) = request.into_parts();
    let mut waiting = Waiting(None);
    let mut first = None;
    let mut pause = FIRST_PAUSE;
    loop {
        let recording = Arc::new(Mutex::new(Recording::default()));
        let recorded = Body::new(Recorded {
            inner: body,
            into: Arc::clone(&recording),
        });
        let response = send(Request::from_parts(copied(&parts), recorded)).await?;
        if !no_leader(response.headers()) {
            return Ok(response);
        }
        let again = {
            let recording = recording.lock().unwrap_or_else(PoisonError::into_inner);
            (recording.ended && !recording.too_long).then(|| recording.data.clone().freeze())
        };
        let started = *first.get_or_insert_with(Instant::now);
        let Some(again) = again.filter(|_| started.elapsed() + pause <= LEADER_WAIT) else {
            return Ok(response);
        };
        waiting.start(waits);
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(LONGEST_PAUSE);
        body = Body::new(Full::new(again));
    }
}

#[cfg(test)]
mod tests {
    use base64::engine::general_purpose;

    use super::*;

    fn headers(status: &str, detail: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("grpc-status", status.parse().unwrap());
        if let Some(name) = detail {
            let encoded = prost::Message::encode_to_vec(&RpcStatus {
                details: vec![Any {
                    type_url: format!("type.googleapis.com/{name}"),
                }],
            });
            headers.insert(
                "grpc-status-details-bin",
                general_purpose::STANDARD_NO_PAD
                    .encode(encoded)
                    .parse()
                    .unwrap(),
            );
        }
        headers
    }

    #[test]
    fn only_unavailable_with_the_no_leader_detail_is_no_leader() {
        assert!(no_leader(&headers("14", Some(NO_LEADER))));
        assert!(!no_leader(&headers("14", None)));
        assert!(!no_leader(&headers(
            "14",
            Some("virtax.machine.NoSuchMachine")
        )));
        assert!(!no_leader(&headers("9", Some(NO_LEADER))));
        assert!(!no_leader(&HeaderMap::new()));
    }
}
