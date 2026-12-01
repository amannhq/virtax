mod api;
mod failure;
mod live;
mod outside;
mod page;
mod questions;
mod sessions;

use std::sync::Arc;

use axum::Router;
use axum::http::HeaderMap;
use axum::routing::{get, post};

pub use api::{Answers, Api, Area, Asked, Call, Following, Input, Opening, Token};
pub use failure::{Class, Failure};
pub use virtax_cluster::configuration::SecretKey;
use virtax_cluster::kek;

#[derive(Clone, Debug)]
pub enum Proving {
    Sessions(SecretKey),
    Tried(Token),
}

#[derive(Clone)]
struct Console {
    api: Api,
    sessions: Arc<sessions::Sessions>,
    proving: Proving,
}

impl Console {
    fn proof(&self, headers: &HeaderMap) -> Option<Token> {
        match &self.proving {
            Proving::Sessions(_) => self.sessions.token(headers),
            Proving::Tried(key) => Some(key.clone()),
        }
    }
}

pub fn console(api: Api, proving: Proving) -> Router {
    let key = match &proving {
        Proving::Sessions(kek) => kek::derive(kek, kek::CONSOLE_COOKIE),
        Proving::Tried(_) => sessions::fresh_key(),
    };
    let console = Console {
        api,
        sessions: Arc::new(sessions::Sessions::new(key)),
        proving,
    };
    Router::new()
        .route(
            "/console/signIn",
            post(questions::sign_in).fallback(page::page),
        )
        .route(
            "/console/signedIn",
            post(questions::signed_in).fallback(page::page),
        )
        .route(
            "/console/signOut",
            post(questions::sign_out).fallback(page::page),
        )
        .route("/console/ask", post(questions::ask).fallback(page::page))
        .route(
            "/console/proving",
            post(questions::proving).fallback(page::page),
        )
        .route("/live/follow", get(live::follow).fallback(page::page))
        .fallback(page::page)
        .layer(axum::middleware::from_fn(outside::same_origin))
        .layer(axum::middleware::from_fn_with_state(
            console.clone(),
            observe_http,
        ))
        .with_state(console)
}

enum ConsoleRoute {
    Question(&'static str),
    Live,
    Spa,
}

fn classify_console_route(method: &axum::http::Method, path: &str) -> ConsoleRoute {
    match (method, path) {
        (&axum::http::Method::POST, "/console/signIn") => ConsoleRoute::Question("/console/signIn"),
        (&axum::http::Method::POST, "/console/signedIn") => {
            ConsoleRoute::Question("/console/signedIn")
        }
        (&axum::http::Method::POST, "/console/signOut") => {
            ConsoleRoute::Question("/console/signOut")
        }
        (&axum::http::Method::POST, "/console/ask") => ConsoleRoute::Question("/console/ask"),
        (&axum::http::Method::POST, "/console/proving") => {
            ConsoleRoute::Question("/console/proving")
        }
        (&axum::http::Method::GET, "/live/follow") => ConsoleRoute::Live,
        _ => ConsoleRoute::Spa,
    }
}

async fn observe_http(
    axum::extract::State(console): axum::extract::State<Console>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use tracing::Instrument;
    use tracing_opentelemetry::OpenTelemetrySpanExt;

    let started = std::time::Instant::now();
    let method = request.method().as_str().to_owned();
    let route = classify_console_route(request.method(), request.uri().path());
    let route_label = match route {
        ConsoleRoute::Question(r) => r,
        ConsoleRoute::Live => "/live/follow",
        ConsoleRoute::Spa => "spa",
    };

    let span = match route {
        ConsoleRoute::Question(matched) => {
            let name = format!("{method} {matched}");
            let span = tracing::info_span!(
                parent: None,
                "http.server",
                otel.name = %name,
                otel.kind = "server",
                http.request.method = %method,
                http.route = matched,
            );
            if console.proof(request.headers()).is_some() {
                let parent = virtax_program::telemetry::propagate::extract_http(request.headers());
                let _ = span.set_parent(parent);
            }
            Some(span)
        }
        ConsoleRoute::Live | ConsoleRoute::Spa => None,
    };

    let response = match &span {
        Some(span) => next.run(request).instrument(span.clone()).await,
        None => next.run(request).await,
    };

    let status = response.status().as_u16();
    let reason = response
        .extensions()
        .get::<failure::FailureReason>()
        .map(|r| r.0.as_str());
    virtax_program::telemetry::http::record_http_server_metrics(
        &method,
        route_label,
        status,
        started.elapsed().as_secs_f64(),
    );
    if let Some(span) = &span {
        virtax_program::telemetry::http::finish_http_server_span(span, status, reason);
    }
    response
}
