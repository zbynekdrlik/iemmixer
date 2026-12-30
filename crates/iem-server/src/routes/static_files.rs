//! The UI's files, embedded at build time. What kind each one is and how long
//! a browser keeps it says `wstack-page`; here is what only this page has.

use std::borrow::Cow;

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};

use crate::{AppState, Assets};

/// The UI's files, and its index for the addresses that only the UI knows.
pub fn static_routes() -> Router<AppState> {
    Router::new()
        .route("/", get(serve))
        .route("/{*path}", get(serve))
}

fn files(name: &str) -> Option<Cow<'static, [u8]>> {
    Assets::get(name).map(|file| file.data)
}

/// The file that answers `path`, where the address does not name it.
pub(super) fn file_for(path: &str) -> Option<&'static str> {
    match path {
        // Browsers ask for it for a page without an icon link of its own
        // (#10); every current one takes a PNG there.
        "/favicon.ico" => Some("icon-192.png"),
        // `/login`, `/<member>`: a file has an ending.
        _ if !path.contains('.') => Some("index.html"),
        _ => None,
    }
}

async fn serve(request: Request) -> Response {
    let path = request.uri().path();
    let answer = match file_for(path) {
        Some(name) => wstack_page::file(files, name, &request),
        None => wstack_page::answer(files, &request),
    };
    let Some(mut answer) = answer else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let headers = answer.headers_mut();
    if path == "/sw.js" {
        // An old worker in the CDN breaks the push notifications.
        headers.insert("cdn-cache-control", HeaderValue::from_static("no-store"));
    }
    if path.ends_with(".mp3") && headers.contains_key(header::CONTENT_TYPE) {
        // `wstack-page` does not know it, and with our `nosniff` a browser
        // believes what it is told.
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
    }
    answer
}
