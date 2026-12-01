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
        .with_state(console)
}
