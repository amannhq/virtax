use std::pin::Pin;
use std::sync::LazyLock;
use std::task::{Context, Poll};
use std::time::Instant;

use http::{HeaderMap, Request, Response};
use http_body::{Body, Frame};
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};
use opentelemetry::trace::Status as OtelStatus;
use opentelemetry::{Context as OtelContext, global};
use tower::{Layer, Service};
use tracing::Instrument;
use tracing_opentelemetry::OpenTelemetrySpanExt;

use super::metrics::rpc;
use super::propagate::{extract_http, inject_http};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustedTrace;

#[derive(Clone)]
pub struct ExtractedContext(pub OtelContext);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrpcTrust {
    Internal,
    AuthenticatedOnly,
    Excluded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RpcTraceMode {
    Traced,
    MetricsOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureClass {
    Invalid,
    Forbidden,
    Missing,
    Conflict,
    Exhausted,
    Unavailable,
}

impl FailureClass {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::Forbidden => "forbidden",
            Self::Missing => "missing",
            Self::Conflict => "conflict",
            Self::Exhausted => "exhausted",
            Self::Unavailable => "unavailable",
        }
    }

    pub const fn from_grpc_code(code: i32) -> Option<Self> {
        match code {
            3 => Some(Self::Invalid),
            7 => Some(Self::Forbidden),
            5 => Some(Self::Missing),
            9 => Some(Self::Conflict),
            8 => Some(Self::Exhausted),
            14 => Some(Self::Unavailable),
            _ => None,
        }
    }

    pub const fn from_http_status(status: u16) -> Option<Self> {
        match status {
            400 => Some(Self::Invalid),
            403 => Some(Self::Forbidden),
            404 => Some(Self::Missing),
            409 => Some(Self::Conflict),
            429 => Some(Self::Exhausted),
            503 => Some(Self::Unavailable),
            _ => None,
        }
    }

    pub const fn server_span_is_error(self) -> bool {
        matches!(self, Self::Unavailable)
    }
}

pub const CANCELLED: i32 = 1;

fn server_status_is_error(code: i32) -> bool {
    if code == 0 || code == CANCELLED {
        return false;
    }
    match FailureClass::from_grpc_code(code) {
        Some(class) => class.server_span_is_error(),
        None => true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestCallKind {
    Traced,
    Streaming,
}

pub fn classify_guest_method(method: &str) -> GuestCallKind {
    let trimmed = method.trim_start_matches('/');
    let Some((service, op)) = trimmed.split_once('/') else {
        return GuestCallKind::Streaming;
    };
    match (service, op) {
        ("virtax.files.Files", _) => GuestCallKind::Traced,
        ("virtax.init.Init", "Begin" | "Told" | "Stop") => GuestCallKind::Traced,
        ("virtax.init.Root", "Which" | "Replace") => GuestCallKind::Traced,
        _ => GuestCallKind::Streaming,
    }
}

pub fn split_grpc_path(path: &str) -> (&str, &str) {
    let trimmed = path.trim_start_matches('/');
    trimmed.split_once('/').unwrap_or((trimmed, ""))
}

pub type Methods = &'static [(&'static str, &'static [&'static str])];

pub const OTHER: &str = "_OTHER";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rpc {
    Known {
        service: &'static str,
        method: &'static str,
    },
    Unknown,
}

impl Rpc {
    pub fn recognise(methods: Methods, path: &str) -> Self {
        let (service, method) = split_grpc_path(path);
        methods
            .iter()
            .find(|(known, _)| *known == service)
            .and_then(|(service, operations)| {
                operations
                    .iter()
                    .find(|known| **known == method)
                    .map(|method| Self::Known { service, method })
            })
            .unwrap_or(Self::Unknown)
    }

    pub const fn service(self) -> &'static str {
        match self {
            Self::Known { service, .. } => service,
            Self::Unknown => OTHER,
        }
    }

    pub const fn method(self) -> &'static str {
        match self {
            Self::Known { method, .. } => method,
            Self::Unknown => OTHER,
        }
    }

    fn mode(self, classify: fn(&str, &str) -> RpcTraceMode) -> RpcTraceMode {
        match self {
            Self::Known { service, method } => classify(service, method),
            Self::Unknown => RpcTraceMode::MetricsOnly,
        }
    }
}

pub fn control_trace_mode(service: &str, method: &str) -> RpcTraceMode {
    match (service, method) {
        ("virtax.control.cluster.Cluster", "Leadership" | "Events") => RpcTraceMode::MetricsOnly,
        ("virtax.control.machine.Machine", "Console") => RpcTraceMode::MetricsOnly,
        ("virtax.control.inside.Inside", "Exec" | "Tunnel" | "Logs" | "Call") => {
            RpcTraceMode::MetricsOnly
        }
        _ => RpcTraceMode::Traced,
    }
}

pub fn nodes_trace_mode(_service: &str, method: &str) -> RpcTraceMode {
    match method {
        "Propose" => RpcTraceMode::Traced,
        _ => RpcTraceMode::MetricsOnly,
    }
}

pub fn workers_trace_mode(service: &str, method: &str) -> RpcTraceMode {
    match (service, method) {
        ("virtax.worker.Workers", _) => RpcTraceMode::Traced,
        _ => RpcTraceMode::MetricsOnly,
    }
}

pub fn orders_trace_mode(_service: &str, method: &str) -> RpcTraceMode {
    match method {
        "Changes" | "Console" | "Telemetry" | "Call" => RpcTraceMode::MetricsOnly,
        _ => RpcTraceMode::Traced,
    }
}

pub fn always_traced(_service: &str, _method: &str) -> RpcTraceMode {
    RpcTraceMode::Traced
}

pub fn metrics_only(_service: &str, _method: &str) -> RpcTraceMode {
    RpcTraceMode::MetricsOnly
}

struct RpcInstruments {
    duration: Histogram<f64>,
    calls: Counter<u64>,
}

static SERVER: LazyLock<RpcInstruments> = LazyLock::new(|| {
    let meter = global::meter("virtax-program");
    RpcInstruments {
        duration: meter
            .f64_histogram(rpc::SERVER_DURATION)
            .with_unit("s")
            .build(),
        calls: meter
            .u64_counter(rpc::SERVER_CALL_COUNT)
            .with_unit("{call}")
            .build(),
    }
});

static CLIENT: LazyLock<RpcInstruments> = LazyLock::new(|| {
    let meter = global::meter("virtax-program");
    RpcInstruments {
        duration: meter
            .f64_histogram(rpc::CLIENT_DURATION)
            .with_unit("s")
            .build(),
        calls: meter
            .u64_counter(rpc::CLIENT_CALL_COUNT)
            .with_unit("{call}")
            .build(),
    }
});

fn rpc_attributes(rpc: Rpc, code: i32) -> Vec<KeyValue> {
    let mut attrs = Vec::with_capacity(5);
    attrs.push(KeyValue::new("rpc.system", "grpc"));
    attrs.push(KeyValue::new("rpc.service", rpc.service()));
    attrs.push(KeyValue::new("rpc.method", rpc.method()));
    attrs.push(KeyValue::new("rpc.grpc.status_code", i64::from(code)));
    if let Some(class) = FailureClass::from_grpc_code(code) {
        attrs.push(KeyValue::new("virtax.failure.class", class.as_str()));
    }
    attrs
}

pub fn record_server_metrics(rpc: Rpc, code: i32, duration_secs: f64) {
    let attrs = rpc_attributes(rpc, code);
    SERVER.duration.record(duration_secs, &attrs);
    SERVER.calls.add(1, &attrs);
}

pub fn record_client_metrics(rpc: Rpc, code: i32, duration_secs: f64) {
    let attrs = rpc_attributes(rpc, code);
    CLIENT.duration.record(duration_secs, &attrs);
    CLIENT.calls.add(1, &attrs);
}

fn grpc_status_from_headers(headers: &HeaderMap) -> Option<(i32, Option<String>)> {
    let code = headers
        .get("grpc-status")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i32>().ok())?;
    let message = headers
        .get("grpc-message")
        .and_then(|v| v.to_str().ok())
        .map(decode_grpc_message);
    Some((code, message))
}

fn decode_grpc_message(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn finish_grpc_span(span: &tracing::Span, code: i32, reason: Option<&str>, is_server: bool) {
    span.set_attribute("rpc.grpc.status_code", i64::from(code));
    if code != 0 {
        if let Some(class) = FailureClass::from_grpc_code(code) {
            span.set_attribute("virtax.failure.class", class.as_str());
        }
        if let Some(reason) = reason
            && !reason.is_empty()
        {
            span.set_attribute("virtax.failure.reason", reason.to_owned());
        }
        let is_error = if is_server {
            server_status_is_error(code)
        } else {
            true
        };
        if is_error {
            span.set_status(OtelStatus::error(reason.unwrap_or("gRPC error").to_owned()));
        }
    }
}

#[derive(Clone, Copy)]
pub struct GrpcServerLayer {
    trust: GrpcTrust,
    methods: Methods,
    classify: fn(&str, &str) -> RpcTraceMode,
    record_metrics: bool,
}

impl GrpcServerLayer {
    pub fn new(
        trust: GrpcTrust,
        methods: Methods,
        classify: fn(&str, &str) -> RpcTraceMode,
    ) -> Self {
        Self {
            trust,
            methods,
            classify,
            record_metrics: true,
        }
    }

    pub fn without_metrics(mut self) -> Self {
        self.record_metrics = false;
        self
    }
}

impl<S> Layer<S> for GrpcServerLayer {
    type Service = GrpcServerService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        GrpcServerService {
            inner,
            layer: *self,
        }
    }
}

#[derive(Clone)]
pub struct GrpcServerService<S> {
    inner: S,
    layer: GrpcServerLayer,
}

impl<S: tonic::server::NamedService> tonic::server::NamedService for GrpcServerService<S> {
    const NAME: &'static str = S::NAME;
}

pub struct MeasuredBody<B> {
    inner: B,
    state: Option<MeasureState>,
}

impl<B> From<B> for MeasuredBody<B> {
    fn from(inner: B) -> Self {
        Self { inner, state: None }
    }
}

impl<B: Default> Default for MeasuredBody<B> {
    fn default() -> Self {
        Self {
            inner: B::default(),
            state: None,
        }
    }
}

struct MeasureState {
    rpc: Rpc,
    started: Instant,
    span: Option<tracing::Span>,
    header_status: Option<(i32, Option<String>)>,
    record_metrics: bool,
    is_server: bool,
}

impl MeasureState {
    fn complete(self, trailer_status: Option<(i32, Option<String>)>) {
        let (code, reason) = trailer_status.or(self.header_status).unwrap_or((0, None));
        let duration = self.started.elapsed().as_secs_f64();
        if self.record_metrics {
            if self.is_server {
                record_server_metrics(self.rpc, code, duration);
            } else {
                record_client_metrics(self.rpc, code, duration);
            }
        }
        if let Some(span) = &self.span {
            finish_grpc_span(span, code, reason.as_deref(), self.is_server);
        }
    }
}

impl<B> Drop for MeasuredBody<B> {
    fn drop(&mut self) {
        if let Some(state) = self.state.take() {
            let cancelled = state
                .header_status
                .clone()
                .unwrap_or((CANCELLED, Some("the call was cancelled".to_owned())));
            state.complete(Some(cancelled));
        }
    }
}

impl<B> Body for MeasuredBody<B>
where
    B: Body + Unpin,
{
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let poll = Pin::new(&mut self.inner).poll_frame(cx);
        match &poll {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(trailers) = frame.trailers_ref()
                    && let Some(status) = grpc_status_from_headers(trailers)
                    && let Some(state) = self.state.take()
                {
                    state.complete(Some(status));
                }
            }
            Poll::Ready(Some(Err(_))) => {
                if let Some(state) = self.state.take() {
                    state.complete(Some((13, Some("stream error".to_owned()))));
                }
            }
            Poll::Ready(None) => {
                if let Some(state) = self.state.take() {
                    state.complete(None);
                }
            }
            Poll::Pending => {}
        }
        poll
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

type BoxFuture<T> = Pin<Box<dyn std::future::Future<Output = T> + Send>>;

impl<S, ReqBody, ResBody> Service<Request<ReqBody>> for GrpcServerService<S>
where
    S: Service<Request<ReqBody>, Response = Response<ResBody>> + Clone + Send + 'static,
    S::Future: Send + 'static,
    S::Error: Send + 'static,
    ReqBody: Send + 'static,
    ResBody: Body + Unpin + Send + 'static,
{
    type Response = Response<MeasuredBody<ResBody>>;
    type Error = S::Error;
    type Future = BoxFuture<Result<Self::Response, Self::Error>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: Request<ReqBody>) -> Self::Future {
        let started = Instant::now();
        let rpc = Rpc::recognise(self.layer.methods, request.uri().path());
        let mode = rpc.mode(self.layer.classify);

        let should_extract = match self.layer.trust {
            GrpcTrust::Internal => true,
            GrpcTrust::AuthenticatedOnly => request.extensions().get::<TrustedTrace>().is_some(),
            GrpcTrust::Excluded => false,
        };
        let parent_cx = match should_extract {
            true => Some(extract_http(request.headers())),
            false => None,
        };

        let span = match mode {
            RpcTraceMode::Traced => {
                let span = tracing::info_span!(
                    parent: None,
                    "grpc.server",
                    otel.name = format_args!("{}/{}", rpc.service(), rpc.method()),
                    otel.kind = "server",
                    rpc.system = "grpc",
                    rpc.service = rpc.service(),
                    rpc.method = rpc.method(),
                );
                if let Some(parent_cx) = parent_cx {
                    let _ = span.set_parent(parent_cx);
                }
                Some(span)
            }
            RpcTraceMode::MetricsOnly => {
                if let Some(parent_cx) = parent_cx {
                    request.extensions_mut().insert(ExtractedContext(parent_cx));
                }
                None
            }
        };

        let exec_span = span.clone();
        let record_metrics = self.layer.record_metrics;
        let mut inner = self.inner.clone();
        std::mem::swap(&mut inner, &mut self.inner);

        let fut = async move {
            let response = match exec_span {
                Some(exec_span) => inner.call(request).instrument(exec_span).await?,
                None => inner.call(request).await?,
            };
            let header_status = grpc_status_from_headers(response.headers());
            let (parts, body) = response.into_parts();
            let measured = MeasuredBody {
                inner: body,
                state: Some(MeasureState {
                    rpc,
                    started,
                    span,
                    header_status,
                    record_metrics,
                    is_server: true,
                }),
            };
            Ok(Response::from_parts(parts, measured))
        };

        Box::pin(fut)
    }
}

#[derive(Clone, Copy)]
pub struct GrpcClientLayer {
    methods: Methods,
    classify: fn(&str, &str) -> RpcTraceMode,
    record_metrics: bool,
    inject: bool,
}

impl GrpcClientLayer {
    pub fn new(methods: Methods, classify: fn(&str, &str) -> RpcTraceMode) -> Self {
        Self {
            methods,
            classify,
            record_metrics: false,
            inject: true,
        }
    }

    pub fn with_metrics(mut self) -> Self {
        self.record_metrics = true;
        self
    }

    pub fn without_injection(mut self) -> Self {
        self.inject = false;
        self
    }
}

impl<S> Layer<S> for GrpcClientLayer {
    type Service = GrpcClientService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        GrpcClientService {
            inner,
            layer: *self,
        }
    }
}

#[derive(Clone)]
pub struct GrpcClientService<S> {
    inner: S,
    layer: GrpcClientLayer,
}

impl<S, ReqBody, ResBody> Service<Request<ReqBody>> for GrpcClientService<S>
where
    S: Service<Request<ReqBody>, Response = Response<ResBody>> + Clone + Send + 'static,
    S::Future: Send + 'static,
    S::Error: std::fmt::Display + Send + 'static,
    ReqBody: Send + 'static,
    ResBody: Body + Unpin + Send + 'static,
{
    type Response = Response<MeasuredBody<ResBody>>;
    type Error = S::Error;
    type Future = BoxFuture<Result<Self::Response, Self::Error>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: Request<ReqBody>) -> Self::Future {
        let started = Instant::now();
        let rpc = Rpc::recognise(self.layer.methods, request.uri().path());
        let mode = rpc.mode(self.layer.classify);

        let span = match mode {
            RpcTraceMode::Traced => Some(tracing::info_span!(
                "grpc.client",
                otel.name = format_args!("{}/{}", rpc.service(), rpc.method()),
                otel.kind = "client",
                rpc.system = "grpc",
                rpc.service = rpc.service(),
                rpc.method = rpc.method(),
            )),
            RpcTraceMode::MetricsOnly => None,
        };

        if self.layer.inject
            && let Some(span) = &span
        {
            inject_http(&span.context(), request.headers_mut());
        }

        let exec_span = span.clone();
        let record_metrics = self.layer.record_metrics;
        let mut inner = self.inner.clone();
        std::mem::swap(&mut inner, &mut self.inner);

        Box::pin(async move {
            let called = match exec_span {
                Some(exec_span) => inner.call(request).instrument(exec_span).await,
                None => inner.call(request).await,
            };
            match called {
                Ok(response) => {
                    let header_status = grpc_status_from_headers(response.headers());
                    let (parts, body) = response.into_parts();
                    let measured = MeasuredBody {
                        inner: body,
                        state: Some(MeasureState {
                            rpc,
                            started,
                            span,
                            header_status,
                            record_metrics,
                            is_server: false,
                        }),
                    };
                    Ok(Response::from_parts(parts, measured))
                }
                Err(error) => {
                    let duration = started.elapsed().as_secs_f64();
                    if record_metrics {
                        record_client_metrics(rpc, 14, duration);
                    }
                    if let Some(span) = &span {
                        let reason = error.to_string();
                        finish_grpc_span(span, 14, Some(&reason), false);
                    }
                    Err(error)
                }
            }
        })
    }
}

pub fn traced_channel(
    channel: tonic::transport::Channel,
    methods: Methods,
    classify: fn(&str, &str) -> RpcTraceMode,
) -> GrpcClientService<tonic::transport::Channel> {
    GrpcClientLayer::new(methods, classify).layer(channel)
}

pub fn measured_channel(
    channel: tonic::transport::Channel,
    methods: Methods,
    classify: fn(&str, &str) -> RpcTraceMode,
) -> GrpcClientService<tonic::transport::Channel> {
    GrpcClientLayer::new(methods, classify)
        .with_metrics()
        .layer(channel)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Server,
    Client,
}

impl Side {
    const fn is_server(self) -> bool {
        matches!(self, Self::Server)
    }
}

pub struct TracedStream<S> {
    inner: S,
    span: Option<tracing::Span>,
    side: Side,
}

impl<S> TracedStream<S> {
    pub fn new(inner: S, span: tracing::Span, side: Side) -> Self {
        Self {
            inner,
            span: Some(span),
            side,
        }
    }
}

impl<S, T> tokio_stream::Stream for TracedStream<S>
where
    S: tokio_stream::Stream<Item = Result<T, tonic::Status>> + Unpin,
{
    type Item = Result<T, tonic::Status>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let polled = Pin::new(&mut self.inner).poll_next(cx);
        match &polled {
            Poll::Ready(Some(Err(status))) => {
                if let Some(span) = self.span.take() {
                    finish_grpc_span(
                        &span,
                        status.code() as i32,
                        Some(status.message()),
                        self.side.is_server(),
                    );
                }
            }
            Poll::Ready(None) => {
                if let Some(span) = self.span.take() {
                    finish_grpc_span(&span, 0, None, self.side.is_server());
                }
            }
            Poll::Ready(Some(Ok(_))) | Poll::Pending => {}
        }
        polled
    }
}

impl<S> Drop for TracedStream<S> {
    fn drop(&mut self) {
        if let Some(span) = self.span.take() {
            finish_grpc_span(
                &span,
                CANCELLED,
                Some("the call was cancelled"),
                self.side.is_server(),
            );
        }
    }
}
