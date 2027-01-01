//! The UI's files, embedded at build time. What kind each one is and how long
//! a browser keeps it says `wstack-page`; here is what only this page has.

use std::borrow::Cow;

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode},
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

/// What shows the notifications; `sw.js` takes it in (#207).
const PUSH_WORKER: &str = "wstack-push.js";

fn files(name: &str) -> Option<Cow<'static, [u8]>> {
    if name == PUSH_WORKER {
        return Some(Cow::Borrowed(wstack_push::WORKER.as_bytes()));
    }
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
    if path == "/sw.js" || path.strip_prefix('/') == Some(PUSH_WORKER) {
        // An old worker in the CDN breaks the push notifications.
        let never = HeaderValue::from_static("no-store");
        answer.headers_mut().insert("cdn-cache-control", never);
    }
    answer
}
