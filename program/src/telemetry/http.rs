use std::sync::LazyLock;

use opentelemetry::metrics::{Counter, Histogram};
use opentelemetry::trace::Status as OtelStatus;
use opentelemetry::{KeyValue, global};
use tracing_opentelemetry::OpenTelemetrySpanExt;

use super::grpc::FailureClass;
use super::metrics::rpc;

struct HttpInstruments {
    duration: Histogram<f64>,
    requests: Counter<u64>,
}

static SERVER: LazyLock<HttpInstruments> = LazyLock::new(|| {
    let meter = global::meter("virtax-program");
    HttpInstruments {
        duration: meter
            .f64_histogram(rpc::HTTP_SERVER_DURATION)
            .with_unit("s")
            .build(),
        requests: meter
            .u64_counter(rpc::HTTP_SERVER_COUNT)
            .with_unit("{request}")
            .build(),
    }
});

pub fn method_name(method: &http::Method) -> &'static str {
    match *method {
        http::Method::GET => "GET",
        http::Method::HEAD => "HEAD",
        http::Method::POST => "POST",
        http::Method::PUT => "PUT",
        http::Method::DELETE => "DELETE",
        http::Method::CONNECT => "CONNECT",
        http::Method::OPTIONS => "OPTIONS",
        http::Method::TRACE => "TRACE",
        http::Method::PATCH => "PATCH",
        _ => super::grpc::OTHER,
    }
}

pub fn record_http_server_metrics(
    method: &'static str,
    route: &'static str,
    status: u16,
    duration_secs: f64,
) {
    let mut attrs = Vec::with_capacity(4);
    attrs.push(KeyValue::new("http.request.method", method));
    attrs.push(KeyValue::new("http.route", route));
    attrs.push(KeyValue::new(
        "http.response.status_code",
        i64::from(status),
    ));
    if let Some(class) = FailureClass::from_http_status(status) {
        attrs.push(KeyValue::new("virtax.failure.class", class.as_str()));
    }
    SERVER.duration.record(duration_secs, &attrs);
    SERVER.requests.add(1, &attrs);
}

pub fn finish_http_server_span(span: &tracing::Span, status: u16, reason: Option<&str>) {
    span.set_attribute("http.response.status_code", i64::from(status));
    if status >= 400 {
        if let Some(class) = FailureClass::from_http_status(status) {
            span.set_attribute("virtax.failure.class", class.as_str());
        }
        if let Some(reason) = reason
            && !reason.is_empty()
        {
            span.set_attribute("virtax.failure.reason", reason.to_owned());
        }
        let is_error = match FailureClass::from_http_status(status) {
            Some(class) => class.server_span_is_error(),
            None => status >= 500,
        };
        if is_error {
            span.set_status(OtelStatus::error(
                reason.unwrap_or("HTTP server error").to_owned(),
            ));
        }
    }
}
