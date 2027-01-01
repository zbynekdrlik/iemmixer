//! Phones of the engineer, for every test that sends a notice: the test
//! itself is the push service of the browser's maker (an external service).

use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use wstack_push::{Device, Key, Phone, Push};

/// The requests the service got, in their order: the path and the body.
pub(crate) type Seen = Arc<Mutex<Vec<(String, Bytes)>>>;

async fn answer(State(seen): State<Seen>, Path(status): Path<u16>, body: Bytes) -> StatusCode {
    seen.lock().unwrap().push((format!("/{status}"), body));
    StatusCode::from_u16(status).unwrap()
}

/// `POST /<status>` answers with that status. Its address, and what it got.
pub(crate) async fn service() -> (String, Seen) {
    let seen = Seen::default();
    let app = axum::Router::new()
        .route("/{status}", post(answer))
        .with_state(seen.clone());
    (serve(app).await, seen)
}

pub(crate) async fn serve(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

/// What was asked for, sorted: the devices are told at the same time.
pub(crate) fn paths(seen: &Seen) -> Vec<String> {
    let mut paths: Vec<String> = (seen.lock().unwrap().iter())
        .map(|(path, _)| path.clone())
        .collect();
    paths.sort();
    paths
}

/// A key of its own in a folder that is gone again.
pub(crate) fn key() -> Key {
    Key::open(&tempfile::tempdir().unwrap().path().join("key")).unwrap()
}

/// What sends to the service at `base`.
pub(crate) fn sender(base: &str) -> Option<Arc<Push>> {
    let push = Push::new(key(), "mailto:ops@example.org").unwrap();
    Some(Arc::new(push.also(base)))
}

pub(crate) fn device(endpoint: &str) -> Device {
    Phone::new(endpoint).device()
}
