use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use opentelemetry_otlp::{
    LogExporter as OtlpLogExporter, MetricExporter as OtlpMetricExporter,
    SpanExporter as OtlpSpanExporter, WithExportConfig, WithHttpConfig, WithTonicConfig,
};
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::logs::v1::logs_service_client::LogsServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::common::v1::{
    AnyValue as ProtoAnyValue, KeyValue as ProtoKeyValue, any_value,
};
use opentelemetry_proto::tonic::resource::v1::Resource as ProtoResource;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::logs::{LogBatch, LogExporter};
use opentelemetry_sdk::metrics::Temporality;
use opentelemetry_sdk::metrics::data::ResourceMetrics;
use opentelemetry_sdk::metrics::exporter::PushMetricExporter;
use opentelemetry_sdk::trace::{SpanData, SpanExporter};
use prost::Message;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tonic::metadata::{MetadataKey, MetadataMap, MetadataValue};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};

use super::config::{
    ExportSettings, Protocol, RESERVED_RESOURCE_KEYS, SecretValue, http_signal_url,
};
use super::vmm::{BatchKind, VmmBatch};

const WARN_INTERVAL: Duration = Duration::from_secs(30);
const EXPORT_TIMEOUT: Duration = Duration::from_secs(10);
const VMM_QUEUE_CAPACITY: usize = 512;

#[derive(Debug, Clone, Default)]
pub(crate) struct WarnGate {
    last: Arc<Mutex<Option<Instant>>>,
}

impl WarnGate {
    pub(crate) fn warn(&self, signal: &str, error: impl fmt::Display) {
        let now = Instant::now();
        let should_print = self.last.lock().is_ok_and(|mut last| match *last {
            Some(previous) if now.duration_since(previous) < WARN_INTERVAL => false,
            _ => {
                *last = Some(now);
                true
            }
        });
        if should_print {
            // Write directly to stderr so exporter warnings never feed back into tracing/OTLP logs.
            eprintln!("telemetry warning ({signal}): collector export failed: {error}");
        }
    }
}

#[derive(Debug)]
pub(crate) struct RateLimitedSpanExporter {
    inner: OtlpSpanExporter,
    gate: WarnGate,
}

impl SpanExporter for RateLimitedSpanExporter {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        if let Err(error) = self.inner.export(batch).await {
            self.gate.warn("traces", &error);
            return Err(error);
        }
        Ok(())
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.inner.set_resource(resource);
    }
}

#[derive(Debug)]
pub(crate) struct RateLimitedLogExporter {
    inner: OtlpLogExporter,
    gate: WarnGate,
}

impl LogExporter for RateLimitedLogExporter {
    async fn export(&self, batch: LogBatch<'_>) -> OTelSdkResult {
        if let Err(error) = self.inner.export(batch).await {
            self.gate.warn("logs", &error);
            return Err(error);
        }
        Ok(())
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.inner.set_resource(resource);
    }
}

#[derive(Debug)]
pub(crate) struct RateLimitedMetricExporter {
    inner: OtlpMetricExporter,
    gate: WarnGate,
}

impl PushMetricExporter for RateLimitedMetricExporter {
    async fn export(&self, metrics: &ResourceMetrics) -> OTelSdkResult {
        if let Err(error) = self.inner.export(metrics).await {
            self.gate.warn("metrics", &error);
            return Err(error);
        }
        Ok(())
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn temporality(&self) -> Temporality {
        self.inner.temporality()
    }
}

fn tonic_metadata(headers: &BTreeMap<String, SecretValue>) -> MetadataMap {
    let mut map = MetadataMap::new();
    for (key, value) in headers {
        if let Ok(key) = MetadataKey::from_bytes(key.to_ascii_lowercase().as_bytes())
            && let Ok(val) = MetadataValue::try_from(value.expose())
        {
            map.insert(key, val);
        }
    }
    map
}

fn http_headers(headers: &BTreeMap<String, SecretValue>) -> HashMap<String, String> {
    headers
        .iter()
        .map(|(k, v)| (k.clone(), v.expose().to_owned()))
        .collect()
}

fn tonic_channel(
    settings: &ExportSettings,
) -> Result<Channel, opentelemetry_otlp::ExporterBuildError> {
    let mut endpoint = Endpoint::from_shared(settings.endpoint.as_str().to_owned())
        .map_err(|error| {
            opentelemetry_otlp::ExporterBuildError::InternalFailure(error.to_string())
        })?
        .timeout(EXPORT_TIMEOUT);
    if settings.endpoint.scheme() == "https" {
        endpoint = endpoint
            .tls_config(ClientTlsConfig::new().with_native_roots())
            .map_err(|error| {
                opentelemetry_otlp::ExporterBuildError::InternalFailure(error.to_string())
            })?;
    }
    Ok(endpoint.connect_lazy())
}

pub(crate) fn build_span_exporter(
    settings: &ExportSettings,
    gate: WarnGate,
) -> Result<RateLimitedSpanExporter, opentelemetry_otlp::ExporterBuildError> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let inner = match settings.protocol {
        Protocol::Grpc => OtlpSpanExporter::builder()
            .with_tonic()
            .with_channel(tonic_channel(settings)?)
            .with_metadata(tonic_metadata(&settings.headers))
            .with_timeout(EXPORT_TIMEOUT)
            .build()?,
        Protocol::Http => OtlpSpanExporter::builder()
            .with_http()
            .with_http_client(reqwest::Client::new())
            .with_endpoint(http_signal_url(&settings.endpoint, "/v1/traces"))
            .with_headers(http_headers(&settings.headers))
            .with_timeout(EXPORT_TIMEOUT)
            .build()?,
    };
    Ok(RateLimitedSpanExporter { inner, gate })
}

pub(crate) fn build_metric_exporter(
    settings: &ExportSettings,
    gate: WarnGate,
) -> Result<RateLimitedMetricExporter, opentelemetry_otlp::ExporterBuildError> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let inner = match settings.protocol {
        Protocol::Grpc => OtlpMetricExporter::builder()
            .with_tonic()
            .with_channel(tonic_channel(settings)?)
            .with_metadata(tonic_metadata(&settings.headers))
            .with_timeout(EXPORT_TIMEOUT)
            .build()?,
        Protocol::Http => OtlpMetricExporter::builder()
            .with_http()
            .with_http_client(reqwest::Client::new())
            .with_endpoint(http_signal_url(&settings.endpoint, "/v1/metrics"))
            .with_headers(http_headers(&settings.headers))
            .with_timeout(EXPORT_TIMEOUT)
            .build()?,
    };
    Ok(RateLimitedMetricExporter { inner, gate })
}

pub(crate) fn build_log_exporter(
    settings: &ExportSettings,
    gate: WarnGate,
) -> Result<RateLimitedLogExporter, opentelemetry_otlp::ExporterBuildError> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let inner = match settings.protocol {
        Protocol::Grpc => OtlpLogExporter::builder()
            .with_tonic()
            .with_channel(tonic_channel(settings)?)
            .with_metadata(tonic_metadata(&settings.headers))
            .with_timeout(EXPORT_TIMEOUT)
            .build()?,
        Protocol::Http => OtlpLogExporter::builder()
            .with_http()
            .with_http_client(reqwest::Client::new())
            .with_endpoint(http_signal_url(&settings.endpoint, "/v1/logs"))
            .with_headers(http_headers(&settings.headers))
            .with_timeout(EXPORT_TIMEOUT)
            .build()?,
    };
    Ok(RateLimitedLogExporter { inner, gate })
}

#[derive(Clone)]
pub struct VmmForwarder {
    sender: mpsc::Sender<VmmBatch>,
    traces: bool,
    logs: bool,
    closing: CancellationToken,
}

pub(crate) struct Forwarding {
    closing: CancellationToken,
    ended: std::sync::mpsc::Receiver<()>,
}

impl Forwarding {
    pub(crate) fn close(self, within: Duration) {
        self.closing.cancel();
        let _ = self.ended.recv_timeout(within);
    }
}

impl VmmForwarder {
    pub(crate) fn start(
        settings: &ExportSettings,
        node: Option<&str>,
        gate: WarnGate,
    ) -> Result<(Self, Forwarding), opentelemetry_otlp::ExporterBuildError> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (sender, mut receiver) = mpsc::channel::<VmmBatch>(VMM_QUEUE_CAPACITY);
        let extra = stamp_attributes(node, &settings.resource);
        let transport = match settings.protocol {
            Protocol::Grpc => ForwardTransport::Grpc {
                channel: tonic_channel(settings)?,
                metadata: tonic_metadata(&settings.headers),
            },
            Protocol::Http => ForwardTransport::Http {
                client: reqwest::Client::new(),
                traces_url: http_signal_url(&settings.endpoint, "/v1/traces"),
                logs_url: http_signal_url(&settings.endpoint, "/v1/logs"),
                headers: settings.headers.clone(),
            },
        };
        let traces = settings.traces;
        let logs = settings.logs;
        let closing = CancellationToken::new();
        let (done, ended) = std::sync::mpsc::channel();
        let closed = closing.clone();
        tokio::spawn(async move {
            loop {
                let batch = tokio::select! {
                    batch = receiver.recv() => batch,
                    () = closed.cancelled() => {
                        receiver.close();
                        receiver.recv().await
                    }
                };
                let Some(batch) = batch else { break };
                if let Err(error) = forward_one(&transport, &extra, batch).await {
                    gate.warn("vmm", error);
                }
            }
            let _ = done.send(());
        });
        Ok((
            Self {
                sender,
                traces,
                logs,
                closing: closing.clone(),
            },
            Forwarding { closing, ended },
        ))
    }

    pub fn closing(&self) -> CancellationToken {
        self.closing.clone()
    }

    pub fn traces(&self) -> bool {
        self.traces
    }

    pub fn logs(&self) -> bool {
        self.logs
    }

    pub fn submit(&self, batch: VmmBatch) {
        let _ = self.sender.try_send(batch);
    }
}

enum ForwardTransport {
    Grpc {
        channel: Channel,
        metadata: MetadataMap,
    },
    Http {
        client: reqwest::Client,
        traces_url: String,
        logs_url: String,
        headers: BTreeMap<String, SecretValue>,
    },
}

fn stamp_attributes(node: Option<&str>, resource: &BTreeMap<String, String>) -> Vec<ProtoKeyValue> {
    let mut out = Vec::new();
    if let Some(node) = node {
        out.push(proto_string_kv("virtax.node.name", node));
    }
    for (key, value) in resource {
        if !RESERVED_RESOURCE_KEYS.contains(&key.as_str()) {
            out.push(proto_string_kv(key, value));
        }
    }
    out
}

fn proto_string_kv(key: &str, value: &str) -> ProtoKeyValue {
    ProtoKeyValue {
        key: key.to_owned(),
        value: Some(ProtoAnyValue {
            value: Some(any_value::Value::StringValue(value.to_owned())),
        }),
        key_strindex: 0,
    }
}

pub(crate) fn apply_stamp(target: &mut Option<ProtoResource>, extra: &[ProtoKeyValue]) {
    let resource = target.get_or_insert_with(ProtoResource::default);
    resource
        .attributes
        .retain(|existing| extra.iter().all(|kv| kv.key != existing.key));
    resource.attributes.extend_from_slice(extra);
}

async fn forward_one(
    transport: &ForwardTransport,
    extra: &[ProtoKeyValue],
    batch: VmmBatch,
) -> Result<(), String> {
    match batch.kind {
        BatchKind::Traces => {
            let mut request = ExportTraceServiceRequest::decode(batch.bytes.as_slice())
                .map_err(|error| error.to_string())?;
            for rs in &mut request.resource_spans {
                apply_stamp(&mut rs.resource, extra);
            }
            match transport {
                ForwardTransport::Grpc { channel, metadata } => {
                    let mut client = TraceServiceClient::new(channel.clone());
                    let mut req = tonic::Request::new(request);
                    *req.metadata_mut() = metadata.clone();
                    client.export(req).await.map_err(|e| e.to_string())?;
                }
                ForwardTransport::Http {
                    client,
                    traces_url,
                    headers,
                    ..
                } => {
                    let mut req = client
                        .post(traces_url)
                        .timeout(EXPORT_TIMEOUT)
                        .header("content-type", "application/x-protobuf");
                    for (k, v) in headers {
                        req = req.header(k, v.expose());
                    }
                    let response = req
                        .body(request.encode_to_vec())
                        .send()
                        .await
                        .map_err(|e| e.to_string())?;
                    if !response.status().is_success() {
                        return Err(format!("HTTP {}", response.status()));
                    }
                }
            }
        }
        BatchKind::Logs => {
            let mut request = ExportLogsServiceRequest::decode(batch.bytes.as_slice())
                .map_err(|error| error.to_string())?;
            for rl in &mut request.resource_logs {
                apply_stamp(&mut rl.resource, extra);
            }
            match transport {
                ForwardTransport::Grpc { channel, metadata } => {
                    let mut client = LogsServiceClient::new(channel.clone());
                    let mut req = tonic::Request::new(request);
                    *req.metadata_mut() = metadata.clone();
                    client.export(req).await.map_err(|e| e.to_string())?;
                }
                ForwardTransport::Http {
                    client,
                    logs_url,
                    headers,
                    ..
                } => {
                    let mut req = client
                        .post(logs_url)
                        .timeout(EXPORT_TIMEOUT)
                        .header("content-type", "application/x-protobuf");
                    for (k, v) in headers {
                        req = req.header(k, v.expose());
                    }
                    let response = req
                        .body(request.encode_to_vec())
                        .send()
                        .await
                        .map_err(|e| e.to_string())?;
                    if !response.status().is_success() {
                        return Err(format!("HTTP {}", response.status()));
                    }
                }
            }
        }
    }
    Ok(())
}
