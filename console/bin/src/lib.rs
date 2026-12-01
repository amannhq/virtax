mod api;
mod failure;
mod json;
mod live;
mod page;
mod questions;
mod sessions;

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};

pub use api::{Answers, Api, Area, Asked, Call, Following, Input, Opening, Token};
pub use failure::{Class, Failure};

#[derive(Clone)]
struct Console {
    api: Api,
    sessions: Arc<sessions::Sessions>,
}

pub fn console(api: Api) -> Router {
    let console = Console {
        api,
        sessions: Arc::default(),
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
        .route("/live/follow", get(live::follow).fallback(page::page))
        .fallback(page::page)
        .with_state(console)
}
