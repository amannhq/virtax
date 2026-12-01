#[cfg(feature = "otel")]
pub mod config;
#[cfg(feature = "otel")]
pub mod export;
pub mod grpc;
pub mod http;
pub mod metrics;
pub mod propagate;
pub mod vmm;

use std::io;
#[cfg(feature = "otel")]
use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_sdk::Resource;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[cfg(feature = "otel")]
use opentelemetry::global;
#[cfg(feature = "otel")]
use opentelemetry::trace::TracerProvider as _;
#[cfg(feature = "otel")]
use opentelemetry_sdk::logs::SdkLoggerProvider;
#[cfg(feature = "otel")]
use opentelemetry_sdk::logs::log_processor_with_async_runtime::BatchLogProcessor;
#[cfg(feature = "otel")]
use opentelemetry_sdk::metrics::SdkMeterProvider;
#[cfg(feature = "otel")]
use opentelemetry_sdk::metrics::periodic_reader_with_async_runtime::PeriodicReader;
#[cfg(feature = "otel")]
use opentelemetry_sdk::runtime::Tokio;
#[cfg(feature = "otel")]
use opentelemetry_sdk::trace::span_processor_with_async_runtime::BatchSpanProcessor;
#[cfg(feature = "otel")]
use opentelemetry_sdk::trace::{Sampler, SdkTracerProvider};

#[cfg(feature = "otel")]
pub use config::{
    ConfigError, ExportSettings, Protocol, Resolved, SampleRatio, SamplerChoice, SecretValue,
    TelemetryConfig,
};
#[cfg(feature = "otel")]
pub use export::VmmForwarder;
pub use vmm::{BatchKind, VmmBatch, VmmSink, VmmTelemetry};

#[cfg(feature = "otel")]
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

const EXPORTER_SILENCE_DIRECTIVES: [&str; 8] = [
    "opentelemetry=off",
    "opentelemetry_sdk=off",
    "opentelemetry_otlp=off",
    "tonic=off",
    "h2=off",
    "hyper=off",
    "hyper_util=off",
    "reqwest=off",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Control,
    Worker,
    Storage,
    Vmm,
    Ingress,
    Console,
}

impl Service {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Control => "virtax-control",
            Self::Worker => "virtax-worker",
            Self::Storage => "virtax-storage",
            Self::Vmm => "virtax-vmm",
            Self::Ingress => "virtax-ingress",
            Self::Console => "virtax-console",
        }
    }
}

fn generate_instance_id() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

fn virtax_log_filter() -> EnvFilter {
    EnvFilter::try_from_env("VIRTAX_LOG").unwrap_or_else(|_| EnvFilter::new("info"))
}

fn otlp_log_filter() -> EnvFilter {
    let mut filter = virtax_log_filter();
    for directive in EXPORTER_SILENCE_DIRECTIVES {
        if let Ok(parsed) = directive.parse() {
            filter = filter.add_directive(parsed);
        }
    }
    filter
}

fn trace_span_filter() -> EnvFilter {
    let mut filter = EnvFilter::new("info");
    for directive in EXPORTER_SILENCE_DIRECTIVES {
        if let Ok(parsed) = directive.parse() {
            filter = filter.add_directive(parsed);
        }
    }
    filter
}

pub fn init_vmm() -> VmmTelemetry {
    use opentelemetry::trace::TracerProvider as _;
    use tracing_subscriber::Layer;

    let resource = Resource::builder_empty()
        .with_attributes([
            KeyValue::new("service.name", Service::Vmm.as_str()),
            KeyValue::new("service.version", crate::BUILD),
            KeyValue::new("service.instance.id", generate_instance_id()),
        ])
        .build();
    let (handle, tracer_provider, logger_provider) = VmmTelemetry::build(resource);
    let tracer = tracer_provider.tracer(Service::Vmm.as_str());

    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(io::stderr)
        .with_filter(virtax_log_filter());
    let trace_layer = tracing_opentelemetry::layer()
        .with_tracer(tracer)
        .with_filter(trace_span_filter());
    let log_layer =
        OpenTelemetryTracingBridge::new(&logger_provider).with_filter(otlp_log_filter());

    tracing_subscriber::registry()
        .with(fmt_layer)
        .with(trace_layer)
        .with(log_layer)
        .init();

    handle
}

#[cfg(feature = "otel")]
#[derive(Debug, thiserror::Error)]
pub enum InitError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("cannot build telemetry exporter: {0}")]
    Exporter(#[from] opentelemetry_otlp::ExporterBuildError),
}

#[cfg(feature = "otel")]
pub struct Telemetry {
    tracer_provider: Option<SdkTracerProvider>,
    meter_provider: Option<SdkMeterProvider>,
    logger_provider: Option<SdkLoggerProvider>,
    vmm_forwarder: Option<VmmForwarder>,
}

#[cfg(feature = "otel")]
impl Telemetry {
    pub fn vmm_forwarder(&self) -> Option<VmmForwarder> {
        self.vmm_forwarder.clone()
    }

    pub fn shutdown(self) {
        if let Some(provider) = self.tracer_provider {
            let _ = provider.force_flush();
            let _ = provider.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
        }
        if let Some(provider) = self.meter_provider {
            let _ = provider.force_flush();
            let _ = provider.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
        }
        if let Some(provider) = self.logger_provider {
            let _ = provider.force_flush();
            let _ = provider.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
        }
    }
}

#[cfg(feature = "otel")]
fn to_sdk_sampler(choice: SamplerChoice) -> Sampler {
    match choice {
        SamplerChoice::AlwaysOn => Sampler::AlwaysOn,
        SamplerChoice::AlwaysOff => Sampler::AlwaysOff,
        SamplerChoice::TraceIdRatio(ratio) => Sampler::TraceIdRatioBased(ratio),
        SamplerChoice::ParentBasedAlwaysOn => Sampler::ParentBased(Box::new(Sampler::AlwaysOn)),
        SamplerChoice::ParentBasedAlwaysOff => Sampler::ParentBased(Box::new(Sampler::AlwaysOff)),
        SamplerChoice::ParentBasedTraceIdRatio(ratio) => {
            Sampler::ParentBased(Box::new(Sampler::TraceIdRatioBased(ratio)))
        }
    }
}

#[cfg(feature = "otel")]
pub fn init(
    service: Service,
    node: Option<&str>,
    config: Option<&TelemetryConfig>,
) -> Result<Telemetry, InitError> {
    use tracing_subscriber::Layer;

    let resolved = config::resolve(config)?;
    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(io::stderr)
        .with_filter(virtax_log_filter());

    let Resolved::Enabled(settings) = resolved else {
        tracing_subscriber::registry().with(fmt_layer).init();
        return Ok(Telemetry {
            tracer_provider: None,
            meter_provider: None,
            logger_provider: None,
            vmm_forwarder: None,
        });
    };

    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut attrs = vec![
        KeyValue::new("service.name", service.as_str()),
        KeyValue::new("service.version", crate::BUILD),
        KeyValue::new("service.instance.id", generate_instance_id()),
    ];
    if let Some(node) = node {
        attrs.push(KeyValue::new("virtax.node.name", node.to_owned()));
    }
    for (key, value) in &settings.resource {
        attrs.push(KeyValue::new(key.clone(), value.clone()));
    }
    let resource = Resource::builder_empty().with_attributes(attrs).build();

    let gate = export::WarnGate::default();

    let tracer_provider = if settings.traces {
        let exporter = export::build_span_exporter(&settings, gate.clone())?;
        let sampler = propagate::VirtaxSampler::new(to_sdk_sampler(settings.sampler));
        let provider = SdkTracerProvider::builder()
            .with_resource(resource.clone())
            .with_sampler(sampler)
            .with_span_processor(BatchSpanProcessor::builder(exporter, Tokio).build())
            .build();
        global::set_tracer_provider(provider.clone());
        Some(provider)
    } else {
        None
    };

    let meter_provider = if settings.metrics {
        let exporter = export::build_metric_exporter(&settings, gate.clone())?;
        let reader = PeriodicReader::builder(exporter, Tokio)
            .with_interval(settings.metrics_interval)
            .build();
        let provider = SdkMeterProvider::builder()
            .with_resource(resource.clone())
            .with_reader(reader)
            .build();
        global::set_meter_provider(provider.clone());
        Some(provider)
    } else {
        None
    };

    let logger_provider = if settings.logs {
        let exporter = export::build_log_exporter(&settings, gate.clone())?;
        let provider = SdkLoggerProvider::builder()
            .with_resource(resource)
            .with_log_processor(BatchLogProcessor::builder(exporter, Tokio).build())
            .build();
        Some(provider)
    } else {
        None
    };

    let vmm_forwarder = if service == Service::Worker && (settings.traces || settings.logs) {
        Some(VmmForwarder::start(&settings, node, gate)?)
    } else {
        None
    };

    let trace_layer = tracer_provider.as_ref().map(|provider| {
        let tracer = provider.tracer(service.as_str());
        tracing_opentelemetry::layer()
            .with_tracer(tracer)
            .with_filter(trace_span_filter())
    });

    let log_layer = logger_provider
        .as_ref()
        .map(|provider| OpenTelemetryTracingBridge::new(provider).with_filter(otlp_log_filter()));

    tracing_subscriber::registry()
        .with(fmt_layer)
        .with(trace_layer)
        .with(log_layer)
        .init();

    Ok(Telemetry {
        tracer_provider,
        meter_provider,
        logger_provider,
        vmm_forwarder,
    })
}

#[cfg(all(test, feature = "otel"))]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::time::Duration;

    use opentelemetry::trace::{
        Link, SpanContext, SpanId, SpanKind, TraceFlags, TraceId, TraceState,
    };
    use opentelemetry_sdk::trace::{Sampler, SamplingDecision, ShouldSample};

    use super::config::{
        ConfigError, Protocol, Resolved, SampleRatio, SamplerChoice, SecretValue, TelemetryConfig,
        http_signal_url, resolve_with,
    };
    use super::grpc::{FailureClass, GuestCallKind, classify_guest_method};
    use super::propagate::VirtaxSampler;

    fn sample_config() -> TelemetryConfig {
        TelemetryConfig {
            endpoint: "http://10.0.0.5:4317".to_owned(),
            protocol: None,
            headers: BTreeMap::from([(
                "authorization".to_owned(),
                SecretValue::new("Bearer secret-1".to_owned()),
            )]),
            traces: None,
            metrics: None,
            logs: None,
            sample: Some(SampleRatio::new(0.25).expect("valid ratio")),
            metrics_every: Some(std::num::NonZeroU64::new(15).expect("non-zero")),
            resource: BTreeMap::from([("cluster.name".to_owned(), "prod".to_owned())]),
        }
    }

    #[test]
    fn env_overrides_and_merges_config() {
        let config = sample_config();
        let env = HashMap::from([
            ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
            ("OTEL_EXPORTER_OTLP_HEADERS", "x-extra=hello%20world"),
            ("OTEL_METRIC_EXPORT_INTERVAL", "5000"),
            (
                "OTEL_RESOURCE_ATTRIBUTES",
                "deployment.environment.name=staging,service.name=ignored",
            ),
        ]);
        let Resolved::Enabled(settings) =
            resolve_with(Some(&config), |k| env.get(k).map(|v| (*v).to_owned())).expect("resolved")
        else {
            panic!("expected enabled telemetry");
        };
        assert_eq!(settings.protocol, Protocol::Http);
        assert_eq!(settings.metrics_interval, Duration::from_millis(5000));
        assert_eq!(
            settings
                .headers
                .get("authorization")
                .map(SecretValue::expose),
            Some("Bearer secret-1")
        );
        assert_eq!(
            settings.headers.get("x-extra").map(SecretValue::expose),
            Some("hello world")
        );
        assert_eq!(
            settings.resource.get("cluster.name").map(String::as_str),
            Some("prod")
        );
        assert_eq!(
            settings
                .resource
                .get("deployment.environment.name")
                .map(String::as_str),
            Some("staging")
        );
        assert!(!settings.resource.contains_key("service.name"));
        assert_eq!(
            http_signal_url(&settings.endpoint, "/v1/traces"),
            "http://10.0.0.5:4317/v1/traces"
        );
    }

    #[test]
    fn secret_value_redacts_debug() {
        let secret = SecretValue::new("Bearer super-secret".to_owned());
        let formatted = format!("{secret:?}");
        assert!(!formatted.contains("super-secret"));
    }

    #[test]
    fn sdk_disabled_turns_off_exporters() {
        let config = sample_config();
        let resolved = resolve_with(Some(&config), |k| {
            (k == "OTEL_SDK_DISABLED").then(|| "true".to_owned())
        })
        .expect("resolved");
        assert_eq!(resolved, Resolved::Disabled);
    }

    #[test]
    fn env_only_uses_same_defaults_as_config() {
        let Resolved::Enabled(settings) = resolve_with(None, |k| {
            (k == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| "https://otlp.example.com".to_owned())
        })
        .expect("resolved") else {
            panic!("expected enabled");
        };
        assert_eq!(settings.protocol, Protocol::Grpc);
        assert!(settings.traces && settings.metrics && settings.logs);
        assert_eq!(
            settings.sampler,
            SamplerChoice::ParentBasedTraceIdRatio(1.0)
        );
        assert_eq!(settings.metrics_interval, Duration::from_secs(30));
    }

    #[test]
    fn invalid_values_refuse_to_start() {
        assert!(matches!(
            resolve_with(None, |k| {
                (k == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| "ftp://bad".to_owned())
            }),
            Err(ConfigError::Endpoint { .. })
        ));
        assert!(matches!(
            resolve_with(None, |k| {
                (k == "OTEL_METRIC_EXPORT_INTERVAL").then(|| "0".to_owned())
            }),
            Err(ConfigError::Env {
                variable: "OTEL_METRIC_EXPORT_INTERVAL",
                ..
            })
        ));
        assert!(matches!(
            resolve_with(None, |k| {
                (k == "OTEL_TRACES_SAMPLER").then(|| "bogus".to_owned())
            }),
            Err(ConfigError::Env {
                variable: "OTEL_TRACES_SAMPLER",
                ..
            })
        ));
    }

    #[test]
    fn virtax_sampler_aligns_root_links_to_avoid_sample_squared() {
        let sampler = VirtaxSampler::new(Sampler::ParentBased(Box::new(Sampler::AlwaysOff)));
        let sampled_sc = SpanContext::new(
            TraceId::from_bytes([1; 16]),
            SpanId::from_bytes([2; 8]),
            TraceFlags::SAMPLED,
            true,
            TraceState::default(),
        );
        let unsampled_sc = SpanContext::new(
            TraceId::from_bytes([1; 16]),
            SpanId::from_bytes([3; 8]),
            TraceFlags::default(),
            true,
            TraceState::default(),
        );
        let res_sampled = sampler.should_sample(
            None,
            TraceId::from_bytes([9; 16]),
            "virtax.machine.start",
            &SpanKind::Internal,
            &[],
            &[Link::new(sampled_sc, vec![], 0)],
        );
        assert_eq!(res_sampled.decision, SamplingDecision::RecordAndSample);

        let res_unsampled = sampler.should_sample(
            None,
            TraceId::from_bytes([9; 16]),
            "virtax.machine.start",
            &SpanKind::Internal,
            &[],
            &[Link::new(unsampled_sc, vec![], 0)],
        );
        assert_eq!(res_unsampled.decision, SamplingDecision::Drop);
    }

    #[test]
    fn exhausted_is_unset_and_unavailable_is_error_on_server_spans() {
        assert!(!FailureClass::Invalid.server_span_is_error());
        assert!(!FailureClass::Forbidden.server_span_is_error());
        assert!(!FailureClass::Missing.server_span_is_error());
        assert!(!FailureClass::Conflict.server_span_is_error());
        assert!(!FailureClass::Exhausted.server_span_is_error());
        assert!(FailureClass::Unavailable.server_span_is_error());
    }

    #[test]
    fn guest_call_classification_matches_spec() {
        assert_eq!(
            classify_guest_method("/virtax.files.Files/Read"),
            GuestCallKind::Traced
        );
        assert_eq!(
            classify_guest_method("/virtax.init.Init/Begin"),
            GuestCallKind::Traced
        );
        assert_eq!(
            classify_guest_method("/virtax.init.Root/Replace"),
            GuestCallKind::Traced
        );
        assert_eq!(
            classify_guest_method("/virtax.init.Init/Exec"),
            GuestCallKind::Streaming
        );
        assert_eq!(
            classify_guest_method("/virtax.init.Init/Tunnel"),
            GuestCallKind::Streaming
        );
        assert_eq!(
            classify_guest_method("/virtax.init.Init/Logs"),
            GuestCallKind::Streaming
        );
    }
}

#[cfg(all(test, feature = "otel"))]
mod e2e_tests;
