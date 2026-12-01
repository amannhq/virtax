use std::error::Error;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use base64::Engine;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use bytes::{Bytes, BytesMut};
use http_body::{Body as HttpBody, Frame, SizeHint};
use http_body_util::Full;
use tokio::sync::watch;
use tokio::time::Instant;
use tonic::Status;
use tonic::body::Body;
use tonic::codegen::StdError;
use tonic::codegen::http::{HeaderMap, Request, Response, request};

pub const LEADER_WAIT: Duration = Duration::from_secs(10);
const FIRST_PAUSE: Duration = Duration::from_millis(200);
const LONGEST_PAUSE: Duration = Duration::from_secs(1);
const KEPT: usize = 4 << 20;
const NO_LEADER: &str = "virtax.cluster.NoLeader";
const UNAVAILABLE: &str = "14";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    pub leader: bool,
    pub api: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    Leader,
    Api,
}

#[derive(Debug, Default)]
pub struct Waits {
    calls: Mutex<(usize, usize)>,
    waiting: watch::Sender<Waiting>,
}

impl Waits {
    pub fn watch(&self) -> watch::Receiver<Waiting> {
        self.waiting.subscribe()
    }

    fn change(&self, why: Why, by: impl FnOnce(usize) -> usize) {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        match why {
            Why::Leader => calls.0 = by(calls.0),
            Why::Api => calls.1 = by(calls.1),
        }
        self.waiting.send_replace(Waiting {
            leader: calls.0 > 0,
            api: calls.1 > 0,
        });
    }
}

struct Held<'a> {
    waits: &'a Waits,
    why: Option<Why>,
}

impl Held<'_> {
    fn hold(&mut self, why: Why) {
        if self.why == Some(why) {
            return;
        }
        self.release();
        self.waits.change(why, |calls| calls + 1);
        self.why = Some(why);
    }

    fn release(&mut self) {
        if let Some(held) = self.why.take() {
            self.waits.change(held, |calls| calls.saturating_sub(1));
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.release();
    }
}

#[derive(Debug)]
pub struct Words {
    pub unanswered: String,
    pub broken: String,
    pub untrusted: String,
    pub misnamed: String,
}

#[derive(Default)]
struct Recording {
    untouched: Option<Body>,
    data: BytesMut,
    touched: bool,
    ended: bool,
    too_long: bool,
}

struct Recorded {
    inner: Option<Body>,
    into: Arc<Mutex<Recording>>,
}

impl Recorded {
    fn lock(&self) -> std::sync::MutexGuard<'_, Recording> {
        self.into.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl HttpBody for Recorded {
    type Data = Bytes;
    type Error = Status;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.inner.is_none() {
            let taken = {
                let mut recording = self.lock();
                recording.touched = true;
                recording.untouched.take()
            };
            self.inner = taken;
        }
        let Some(inner) = self.inner.as_mut() else {
            return Poll::Ready(None);
        };
        let polled = Pin::new(inner).poll_frame(cx);
        let ended = self.inner.as_ref().is_some_and(HttpBody::is_end_stream);
        let mut recording = self.lock();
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
        if ended {
            recording.ended = true;
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        match &self.inner {
            Some(inner) => {
                let ended = inner.is_end_stream();
                if ended {
                    self.lock().ended = true;
                }
                ended
            }
            None => self
                .lock()
                .untouched
                .as_ref()
                .is_none_or(HttpBody::is_end_stream),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match &self.inner {
            Some(inner) => inner.size_hint(),
            None => self
                .lock()
                .untouched
                .as_ref()
                .map(HttpBody::size_hint)
                .unwrap_or_default(),
        }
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

#[derive(Debug, PartialEq, Eq)]
enum Certificate {
    Untrusted,
    Misnamed,
}

fn causes<'a>(error: &'a (dyn Error + 'static)) -> impl Iterator<Item = &'a (dyn Error + 'static)> {
    std::iter::successors(Some(error), |&error: &&'a (dyn Error + 'static)| {
        error
            .downcast_ref::<std::io::Error>()
            .and_then(|io| io.get_ref().map(|inner| inner as &(dyn Error + 'static)))
            .or_else(|| error.source())
    })
}

fn certificate(error: &(dyn Error + 'static)) -> Option<Certificate> {
    causes(error).find_map(|cause| match cause.downcast_ref::<rustls::Error>()? {
        rustls::Error::InvalidCertificate(
            rustls::CertificateError::NotValidForName
            | rustls::CertificateError::NotValidForNameContext { .. },
        ) => Some(Certificate::Misnamed),
        rustls::Error::InvalidCertificate(_) | rustls::Error::NoCertificatesPresented => {
            Some(Certificate::Untrusted)
        }
        _ => None,
    })
}

fn own<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a Status> {
    error.downcast_ref::<Status>()
}

fn plain(status: Status) -> StdError {
    Box::new(status)
}

pub async fn through<F, Fut>(
    waits: &Waits,
    words: &Words,
    request: Request<Body>,
    mut send: F,
) -> Result<Response<Body>, StdError>
where
    F: FnMut(Request<Body>) -> Fut,
    Fut: Future<Output = Result<Response<Body>, StdError>>,
{
    let (parts, mut body) = request.into_parts();
    let mut held = Held { waits, why: None };
    let mut first = None;
    let mut pause = FIRST_PAUSE;
    loop {
        let recording = Arc::new(Mutex::new(Recording {
            untouched: Some(body),
            ..Recording::default()
        }));
        let recorded = Body::new(Recorded {
            inner: None,
            into: Arc::clone(&recording),
        });
        let sent = send(Request::from_parts(copied(&parts), recorded)).await;
        let started = *first.get_or_insert_with(Instant::now);
        let in_time = started.elapsed() + pause <= LEADER_WAIT;
        let next = decide(&recording, sent, in_time, words);
        let (again, why) = match next {
            Next::Give(given) => return given,
            Next::Again(again, why) => (again, why),
        };
        held.hold(why);
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(LONGEST_PAUSE);
        body = again;
    }
}

enum Next {
    Give(Result<Response<Body>, StdError>),
    Again(Body, Why),
}

fn decide(
    recording: &Mutex<Recording>,
    sent: Result<Response<Body>, StdError>,
    in_time: bool,
    words: &Words,
) -> Next {
    let mut recording = recording.lock().unwrap_or_else(PoisonError::into_inner);
    match sent {
        Ok(response) if !no_leader(response.headers()) => Next::Give(Ok(response)),
        Ok(response) => {
            let again = (recording.ended && !recording.too_long && in_time)
                .then(|| Body::new(Full::new(recording.data.clone().freeze())));
            match again {
                Some(again) => Next::Again(again, Why::Leader),
                None => Next::Give(Ok(response)),
            }
        }
        Err(error) => {
            let error: &(dyn Error + 'static) = error.as_ref();
            let unsent = recording.untouched.take().filter(|_| !recording.touched);
            match certificate(error) {
                Some(Certificate::Untrusted) => {
                    return Next::Give(Err(plain(Status::unavailable(words.untrusted.clone()))));
                }
                Some(Certificate::Misnamed) => {
                    return Next::Give(Err(plain(Status::unavailable(words.misnamed.clone()))));
                }
                None => {}
            }
            match unsent {
                Some(again) if in_time => Next::Again(again, Why::Api),
                Some(_) => {
                    tracing::debug!(%error, "the call could not be sent");
                    let given = own(error).cloned();
                    Next::Give(Err(plain(
                        given.unwrap_or_else(|| Status::unavailable(words.unanswered.clone())),
                    )))
                }
                None => {
                    tracing::debug!(%error, "the connection broke after the call was sent");
                    let given = own(error).cloned();
                    Next::Give(Err(plain(
                        given.unwrap_or_else(|| Status::unavailable(words.broken.clone())),
                    )))
                }
            }
        }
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
        assert!(
            !no_leader(&headers("14", Some("virtax.cluster.OutcomeUnknown"))),
            "a change that may have been made is never made again by waiting"
        );
    }

    #[test]
    fn a_certificate_refusal_is_found_inside_an_io_error() {
        let wrapped = std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
        );
        assert_eq!(certificate(&wrapped), Some(Certificate::Untrusted));
        let named = std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidForName),
        );
        assert_eq!(certificate(&named), Some(Certificate::Misnamed));
        let eof = std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "tls handshake eof");
        assert_eq!(certificate(&eof), None);
    }
}
