use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use include_dir::{Dir, File, include_dir};

static PAGE: Dir<'_> = include_dir!("$OUT_DIR/page");

const INDEX: &str = "index.html";

pub async fn page(method: Method, uri: Uri) -> Response {
    if !matches!(method, Method::GET | Method::HEAD) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = match uri.path().trim_start_matches('/') {
        "" => INDEX,
        path => path,
    };
    match PAGE.get_file(path) {
        Some(file) => served(path, file),
        None => match PAGE.get_file(INDEX) {
            Some(index) => served(INDEX, index),
            None => StatusCode::NOT_FOUND.into_response(),
        },
    }
}

fn served(path: &str, file: &'static File<'static>) -> Response {
    let kind = mime_guess::from_path(path).first_or_octet_stream();
    ([(header::CONTENT_TYPE, kind.as_ref())], file.contents()).into_response()
}
