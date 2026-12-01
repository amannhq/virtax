use axum::extract::Query;
use axum::extract::State;
use axum::extract::rejection::QueryRejection;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::Console;
use crate::api::{Answers, Asked, Call, Input, Token};
use crate::failure::{Class, Failure};
use crate::page;

#[derive(Deserialize)]
pub struct Following {
    area: String,
    operation: String,
    request: Option<String>,
}

enum Up {
    Kept,
    Gone,
    Failed(Failure),
}

pub async fn follow(
    State(console): State<Console>,
    uri: Uri,
    headers: HeaderMap,
    following: Result<Query<Following>, QueryRejection>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let Ok(upgrade) = upgrade else {
        return page::page(Method::GET, uri).await;
    };
    let asked = following
        .map_err(|rejection| {
            Failure::new(
                Class::Invalid,
                "the request is not what the operation takes",
            )
            .with("error", rejection.body_text())
        })
        .and_then(|Query(following)| asked(following));
    let token = console
        .sessions
        .token(crate::sessions::BrowserId::of(&headers).as_ref());
    upgrade.on_upgrade(move |socket| run(socket, console, asked, token))
}

fn asked(following: Following) -> Result<Asked, Failure> {
    let request = match following.request {
        Some(request) => serde_json::from_str(&request).map_err(|error| {
            Failure::new(Class::Invalid, "the request is not JSON").with("error", error.to_string())
        })?,
        None => Value::Object(Map::new()),
    };
    Asked::parse(Call {
        area: following.area,
        operation: following.operation,
        request,
    })
}

async fn run(
    mut socket: WebSocket,
    console: Console,
    asked: Result<Asked, Failure>,
    token: Option<Token>,
) {
    let answers = match opened(&mut socket, &console, asked, token).await {
        Ok(Some(answers)) => answers,
        Ok(None) => return,
        Err(failure) => return end(socket, Some(failure)).await,
    };
    let (mut answers, input) = answers;
    loop {
        tokio::select! {
            answer = answers.next() => match answer {
                Some(Ok(answer)) => {
                    if socket.send(Message::Text(answer.to_string().into())).await.is_err() {
                        return;
                    }
                }
                Some(Err(failure)) => return end(socket, Some(failure)).await,
                None => return end(socket, None).await,
            },
            up = socket.recv() => match upward(up, input.as_ref()).await {
                Up::Kept => {}
                Up::Gone => return,
                Up::Failed(failure) => return end(socket, Some(failure)).await,
            },
        }
    }
}

async fn opened(
    socket: &mut WebSocket,
    console: &Console,
    asked: Result<Asked, Failure>,
    token: Option<Token>,
) -> Result<Option<(Answers, Option<Input>)>, Failure> {
    let asked = asked?;
    let token = token.ok_or_else(Failure::unproven)?;
    let following = console.api.follow(asked, Some(&token))?;
    let input = following.input;
    let opening = following.opening.open();
    tokio::pin!(opening);
    loop {
        tokio::select! {
            opened = &mut opening => return opened.map(|answers| Some((answers, input))),
            up = socket.recv() => match upward(up, input.as_ref()).await {
                Up::Kept => {}
                Up::Gone => return Ok(None),
                Up::Failed(failure) => return Err(failure),
            },
        }
    }
}

async fn upward(up: Option<Result<Message, axum::Error>>, input: Option<&Input>) -> Up {
    let text = match up {
        Some(Ok(Message::Text(text))) => text.as_bytes().to_vec(),
        Some(Ok(Message::Binary(bytes))) => bytes.to_vec(),
        Some(Ok(Message::Ping(_) | Message::Pong(_))) => return Up::Kept,
        Some(Ok(Message::Close(_)) | Err(_)) | None => return Up::Gone,
    };
    let Some(input) = input else {
        return Up::Kept;
    };
    let sent =
        match serde_json::from_slice::<Value>(&text) {
            Ok(value) => input.send(value).await,
            Err(error) => Err(Failure::new(Class::Invalid, "the input is not JSON")
                .with("error", error.to_string())),
        };
    match sent {
        Ok(()) => Up::Kept,
        Err(failure) => Up::Failed(failure),
    }
}

async fn end(mut socket: WebSocket, failure: Option<Failure>) {
    if let Some(failure) = failure
        && socket
            .send(Message::Text(failure.to_json().to_string().into()))
            .await
            .is_err()
    {
        return;
    }
    let closing = CloseFrame {
        code: close_code::NORMAL,
        reason: "".into(),
    };
    if socket.send(Message::Close(Some(closing))).await.is_err() {
        tracing::debug!("the page left before the stream ended");
    }
}
