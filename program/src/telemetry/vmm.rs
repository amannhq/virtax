use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry::logs::AnyValue;
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::transform::common::tonic::ResourceAttributesWithSchema;
use opentelemetry_proto::transform::logs::tonic::group_logs_by_resource_and_scope;
use opentelemetry_proto::transform::trace::tonic::group_spans_by_resource_and_scope;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::logs::log_processor_with_async_runtime::BatchLogProcessor;
use opentelemetry_sdk::logs::{LogBatch, LogExporter, SdkLoggerProvider};
use opentelemetry_sdk::runtime::Tokio;
use opentelemetry_sdk::trace::span_processor_with_async_runtime::BatchSpanProcessor;
use opentelemetry_sdk::trace::{Sampler, SdkTracerProvider, SpanData, SpanExporter};
use prost::Message;
use tokio::sync::mpsc;

const STREAM_CAPACITY: usize = 256;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchKind {
    Traces,
    Logs,
}

#[derive(Debug, Clone)]
pub struct VmmBatch {
    pub kind: BatchKind,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
struct SinkState {
    traces: bool,
    logs: bool,
    sender: Option<mpsc::Sender<VmmBatch>>,
}

#[derive(Debug, Clone, Default)]
pub struct VmmSink {
    inner: Arc<Mutex<SinkState>>,
    machine: Arc<RwLock<Option<String>>>,
}

impl VmmSink {
    pub fn subscribe(&self, traces: bool, logs: bool) -> mpsc::Receiver<VmmBatch> {
        let (tx, rx) = mpsc::channel(STREAM_CAPACITY);
        if let Ok(mut guard) = self.inner.lock() {
            guard.traces = traces;
            guard.logs = logs;
            guard.sender = Some(tx);
        }
        rx
    }

    pub fn set_machine(&self, machine: Option<String>) {
        if let Ok(mut guard) = self.machine.write() {
            *guard = machine;
        }
    }

    pub fn close(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.sender = None;
        }
    }

    fn machine(&self) -> Option<String> {
        self.machine.read().ok().and_then(|guard| guard.clone())
    }

    fn send(&self, kind: BatchKind, bytes: Vec<u8>) {
        let sender = self.inner.lock().ok().and_then(|guard| {
            let enabled = match kind {
                BatchKind::Traces => guard.traces,
                BatchKind::Logs => guard.logs,
            };
            enabled.then(|| guard.sender.clone()).flatten()
        });
        if let Some(tx) = sender {
            let _ = tx.try_send(VmmBatch { kind, bytes });
        }
    }

    fn accepts(&self, kind: BatchKind) -> bool {
        self.inner.lock().is_ok_and(|guard| {
            let enabled = match kind {
                BatchKind::Traces => guard.traces,
                BatchKind::Logs => guard.logs,
            };
            enabled && guard.sender.as_ref().is_some_and(|tx| !tx.is_closed())
        })
    }
}

#[derive(Debug)]
struct VmmSpanExporter {
    sink: VmmSink,
    resource: Mutex<ResourceAttributesWithSchema>,
}

impl SpanExporter for VmmSpanExporter {
    async fn export(&self, mut batch: Vec<SpanData>) -> OTelSdkResult {
        if !self.sink.accepts(BatchKind::Traces) || batch.is_empty() {
            return Ok(());
        }
        if let Some(machine) = self.sink.machine() {
            for span in &mut batch {
                let has_machine = span
                    .attributes
                    .iter()
                    .any(|kv| kv.key.as_str() == "virtax.machine.id");
                if !has_machine {
                    span.attributes
                        .push(KeyValue::new("virtax.machine.id", machine.clone()));
                }
            }
        }
        let bytes = {
            let guard = self.resource.lock();
            let fallback = ResourceAttributesWithSchema::default();
            let resource = guard.as_deref().unwrap_or(&fallback);
            let resource_spans = group_spans_by_resource_and_scope(batch, resource);
            ExportTraceServiceRequest { resource_spans }.encode_to_vec()
        };
        self.sink.send(BatchKind::Traces, bytes);
        Ok(())
    }

    fn set_resource(&mut self, resource: &Resource) {
        if let Ok(mut guard) = self.resource.lock() {
            *guard = resource.into();
        }
    }
}

#[derive(Debug)]
struct VmmLogExporter {
    sink: VmmSink,
    resource: Mutex<ResourceAttributesWithSchema>,
}

impl LogExporter for VmmLogExporter {
    async fn export(&self, batch: LogBatch<'_>) -> OTelSdkResult {
        if !self.sink.accepts(BatchKind::Logs) {
            return Ok(());
        }
        let mut resource_logs = {
            let guard = self.resource.lock();
            let fallback = ResourceAttributesWithSchema::default();
            let resource = guard.as_deref().unwrap_or(&fallback);
            group_logs_by_resource_and_scope(&batch, resource)
        };
        if let Some(machine) = self.sink.machine() {
            for rl in &mut resource_logs {
                for sl in &mut rl.scope_logs {
                    for record in &mut sl.log_records {
                        let has_machine = record
                            .attributes
                            .iter()
                            .any(|kv| kv.key == "virtax.machine.id");
                        if !has_machine {
                            record.attributes.push(
                                opentelemetry_proto::tonic::common::v1::KeyValue {
                                    key: "virtax.machine.id".to_owned(),
                                    value: Some(
                                        opentelemetry_proto::tonic::common::v1::AnyValue::from(
                                            AnyValue::from(machine.clone()),
                                        ),
                                    ),
                                    key_strindex: 0,
                                },
                            );
                        }
                    }
                }
            }
        }
        if resource_logs.is_empty() {
            return Ok(());
        }
        let bytes = ExportLogsServiceRequest { resource_logs }.encode_to_vec();
        self.sink.send(BatchKind::Logs, bytes);
        Ok(())
    }

    fn set_resource(&mut self, resource: &Resource) {
        if let Ok(mut guard) = self.resource.lock() {
            *guard = resource.into();
        }
    }
}

pub struct VmmTelemetry {
    sink: VmmSink,
    tracer_provider: SdkTracerProvider,
    logger_provider: SdkLoggerProvider,
}

impl VmmTelemetry {
    pub(crate) fn build(resource: Resource) -> (Self, SdkTracerProvider, SdkLoggerProvider) {
        let sink = VmmSink::default();
        let span_exporter = VmmSpanExporter {
            sink: sink.clone(),
            resource: Mutex::new((&resource).into()),
        };
        let log_exporter = VmmLogExporter {
            sink: sink.clone(),
            resource: Mutex::new((&resource).into()),
        };
        let tracer_provider = SdkTracerProvider::builder()
            .with_resource(resource.clone())
            .with_sampler(Sampler::ParentBased(Box::new(Sampler::AlwaysOff)))
            .with_span_processor(BatchSpanProcessor::builder(span_exporter, Tokio).build())
            .build();
        let logger_provider = SdkLoggerProvider::builder()
            .with_resource(resource)
            .with_log_processor(BatchLogProcessor::builder(log_exporter, Tokio).build())
            .build();
        let handle = Self {
            sink,
            tracer_provider: tracer_provider.clone(),
            logger_provider: logger_provider.clone(),
        };
        (handle, tracer_provider, logger_provider)
    }

    pub fn sink(&self) -> VmmSink {
        self.sink.clone()
    }

    pub fn set_machine(&self, machine: Option<String>) {
        self.sink.set_machine(machine);
    }

    pub fn shutdown(self) {
        let _ = self.tracer_provider.force_flush();
        let _ = self.logger_provider.force_flush();
        let _ = self.tracer_provider.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
        let _ = self.logger_provider.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
        self.sink.close();
    }
}
