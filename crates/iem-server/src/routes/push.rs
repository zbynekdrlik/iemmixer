//! Web Push (F21): the VAPID public key and the engineer's subscriptions.

use axum::{Json, http::StatusCode, response::IntoResponse};
use wstack_push::Device;

use crate::AppState;

/// The key a browser needs to turn a device on (reaperiem#133); null when the
/// server sends no notices.
pub(super) async fn get_vapid_key(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> impl IntoResponse {
    let key = state.push.as_ref().map(|push| push.public());
    Json(serde_json::json!({ "key": key }))
}

/// Keeps a device of the engineer (engineer-only) (reaperiem#133), when it is
/// one: the server will send to its address.
pub(super) async fn push_subscribe(
    axum::extract::State(state): axum::extract::State<AppState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    let refused =
        |status: StatusCode, why: String| (status, Json(serde_json::json!({ "error": why })));
    if crate::login::engineer(&state, &headers).is_err() {
        return refused(StatusCode::FORBIDDEN, "engineer access required".into());
    }
    let Ok(device) = serde_json::from_value::<Device>(body) else {
        let why = "missing endpoint, p256dh, or auth";
        return refused(StatusCode::BAD_REQUEST, why.into());
    };
    let Some(push) = &state.push else {
        let why = "the server sends no notices";
        return refused(StatusCode::SERVICE_UNAVAILABLE, why.into());
    };
    if let Err(unfit) = push.knows(&device) {
        return refused(StatusCode::BAD_REQUEST, unfit.to_string());
    }
    match state.push_store.write().await.add(device) {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))),
        Err(e) => refused(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("save failed: {e}"),
        ),
    }
}

/// Remove a stored push subscription by endpoint URL (engineer-only) (reaperiem#188).
///
/// Idempotent: returns 200 even if the endpoint is not in the store. The leaving
/// client is the source of truth for which endpoint to forget — the server has
/// no per-member association to look it up otherwise.
pub(super) async fn push_unsubscribe(
    axum::extract::State(state): axum::extract::State<AppState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> impl IntoResponse {
    if crate::login::engineer(&state, &headers).is_err() {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "engineer access required" })),
        );
    }

    let endpoint = body["endpoint"].as_str().unwrap_or("").to_string();
    if endpoint.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "missing endpoint" })),
        );
    }

    let mut store = state.push_store.write().await;
    store.remove(&[endpoint]);
    (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
}
