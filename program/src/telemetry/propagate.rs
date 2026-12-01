use std::collections::HashMap;

use opentelemetry::Context;
use opentelemetry::propagation::{Extractor, Injector, TextMapPropagator};
use opentelemetry::trace::{Link, SpanContext, SpanKind, TraceContextExt, TraceId, TraceState};
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::{Sampler, SamplingDecision, SamplingResult, ShouldSample};
use tracing_opentelemetry::OpenTelemetrySpanExt;

use crate::TraceContext;

#[derive(Debug, Clone)]
pub struct VirtaxSampler {
    base: Sampler,
}

impl VirtaxSampler {
    pub fn new(base: Sampler) -> Self {
        Self { base }
    }
}

impl ShouldSample for VirtaxSampler {
    fn should_sample(
        &self,
        parent_context: Option<&Context>,
        trace_id: TraceId,
        name: &str,
        span_kind: &SpanKind,
        attributes: &[opentelemetry::KeyValue],
        links: &[Link],
    ) -> SamplingResult {
        let has_valid_parent = parent_context.is_some_and(|cx| cx.span().span_context().is_valid());
        if !has_valid_parent
            && let Some(link) = links.first()
            && link.span_context.is_valid()
        {
            let decision = match link.span_context.is_sampled() {
                true => SamplingDecision::RecordAndSample,
                false => SamplingDecision::Drop,
            };
            return SamplingResult {
                decision,
                attributes: Vec::new(),
                trace_state: TraceState::default(),
            };
        }
        self.base
            .should_sample(parent_context, trace_id, name, span_kind, attributes, links)
    }
}

struct MapCarrier(HashMap<String, String>);

impl Extractor for MapCarrier {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(&key.to_ascii_lowercase()).map(String::as_str)
    }

    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(String::as_str).collect()
    }
}

impl Injector for MapCarrier {
    fn set(&mut self, key: &str, value: String) {
        self.0.insert(key.to_ascii_lowercase(), value);
    }
}

pub fn current_trace_context() -> Option<TraceContext> {
    let cx = tracing::Span::current().context();
    trace_context_from_otel(&cx)
}

pub fn trace_context_from_otel(cx: &Context) -> Option<TraceContext> {
    if !cx.span().span_context().is_valid() {
        return None;
    }
    let mut carrier = MapCarrier(HashMap::new());
    TraceContextPropagator::new().inject_context(cx, &mut carrier);
    let traceparent = carrier.0.remove("traceparent")?;
    let tracestate = carrier.0.remove("tracestate").filter(|s| !s.is_empty());
    Some(TraceContext {
        traceparent,
        tracestate,
    })
}

pub fn extract_trace_context(trace: &TraceContext) -> Context {
    let mut map = HashMap::new();
    map.insert("traceparent".to_owned(), trace.traceparent.clone());
    if let Some(state) = &trace.tracestate {
        map.insert("tracestate".to_owned(), state.clone());
    }
    TraceContextPropagator::new().extract(&MapCarrier(map))
}

pub fn span_context_from_trace(trace: &TraceContext) -> Option<SpanContext> {
    let cx = extract_trace_context(trace);
    let span_context = cx.span().span_context().clone();
    span_context.is_valid().then_some(span_context)
}

pub fn link_span(span: &tracing::Span, trace: Option<&TraceContext>) {
    if let Some(trace) = trace
        && let Some(sc) = span_context_from_trace(trace)
    {
        span.add_link(sc);
    }
}

pub fn parent_span(span: &tracing::Span, trace: Option<&TraceContext>) {
    if let Some(trace) = trace {
        let cx = extract_trace_context(trace);
        if cx.span().span_context().is_valid() {
            let _ = span.set_parent(cx);
        }
    }
}

struct MetadataExtractor<'a>(&'a tonic::metadata::MetadataMap);

impl Extractor for MetadataExtractor<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(|value| value.to_str().ok())
    }

    fn keys(&self) -> Vec<&str> {
        self.0
            .keys()
            .filter_map(|key| match key {
                tonic::metadata::KeyRef::Ascii(key) => Some(key.as_str()),
                tonic::metadata::KeyRef::Binary(_) => None,
            })
            .collect()
    }
}

struct MetadataInjector<'a>(&'a mut tonic::metadata::MetadataMap);

impl Injector for MetadataInjector<'_> {
    fn set(&mut self, key: &str, value: String) {
        if let Ok(key) = tonic::metadata::MetadataKey::from_bytes(key.as_bytes())
            && let Ok(val) = tonic::metadata::MetadataValue::try_from(value)
        {
            self.0.insert(key, val);
        }
    }
}

pub fn extract_grpc(metadata: &tonic::metadata::MetadataMap) -> Context {
    TraceContextPropagator::new().extract(&MetadataExtractor(metadata))
}

pub fn inject_grpc(cx: &Context, metadata: &mut tonic::metadata::MetadataMap) {
    TraceContextPropagator::new().inject_context(cx, &mut MetadataInjector(metadata));
}

struct HeaderExtractor<'a>(&'a http::HeaderMap);

impl Extractor for HeaderExtractor<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(|value| value.to_str().ok())
    }

    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(http::HeaderName::as_str).collect()
    }
}

struct HeaderInjector<'a>(&'a mut http::HeaderMap);

impl Injector for HeaderInjector<'_> {
    fn set(&mut self, key: &str, value: String) {
        if let Ok(name) = http::HeaderName::from_bytes(key.as_bytes())
            && let Ok(val) = http::HeaderValue::from_str(&value)
        {
            self.0.insert(name, val);
        }
    }
}

pub fn extract_http(headers: &http::HeaderMap) -> Context {
    TraceContextPropagator::new().extract(&HeaderExtractor(headers))
}

pub fn inject_http(cx: &Context, headers: &mut http::HeaderMap) {
    TraceContextPropagator::new().inject_context(cx, &mut HeaderInjector(headers));
}
