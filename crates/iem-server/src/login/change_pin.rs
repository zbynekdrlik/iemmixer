//! `POST /api/auth/change-pin`.
//!
//! - The engineer sets any member's PIN (`member`, no old PIN), or their own
//!   with `member = "engineer"`.
//! - A member changes their own (`old_pin`; `member` is not read). A wrong
//!   one counts against the guard as it does at the login.
//!
//! A change ends every login made with the PIN before, on every device.
//! Whoever changed their own is let in anew: the answer carries the cookie.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use iem_core::ApiError;
use serde::Deserialize;
use wstack_login::Refusal;

use super::{person_exists, viewer};
use crate::AppState;
use crate::pin_store::{ENGINEER_ID, is_valid_pin_format};

#[derive(Debug, Deserialize)]
pub struct ChangePinRequest {
    /// A member's current PIN; not read from the engineer.
    pub old_pin: Option<String>,
    pub new_pin: String,
    /// Whose PIN the engineer sets; not read from a member.
    pub member: Option<String>,
}

fn answer(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(ApiError::new(code, message))).into_response()
}

/// Why the current PIN was not taken.
fn refused(why: &Refusal) -> Response {
    match why {
        Refusal::Wrong | Refusal::NoPin => answer(
            StatusCode::UNAUTHORIZED,
            "INVALID_PIN",
            "Current PIN is incorrect",
        ),
        Refusal::Wait(rest) => {
            let seconds = rest.as_millis().div_ceil(1000).max(1);
            let after = [(header::RETRY_AFTER, seconds.to_string())];
            let body = ApiError::new("TOO_MANY_ATTEMPTS", "Too many attempts, try again later");
            (StatusCode::TOO_MANY_REQUESTS, after, Json(body)).into_response()
        }
        Refusal::Fault => answer(
            StatusCode::INTERNAL_SERVER_ERROR,
            "HASH_ERROR",
            "PIN check failed",
        ),
    }
}

pub async fn change_pin(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<ChangePinRequest>,
) -> Response {
    let by = match viewer(&state, &headers) {
        Ok(by) => by,
        Err(reject) => return reject.into_response(),
    };
    if !is_valid_pin_format(&req.new_pin) {
        return answer(
            StatusCode::BAD_REQUEST,
            "INVALID_FORMAT",
            "PIN must be exactly 4 digits",
        );
    }
    let client = state.host.client(peer.ip(), &headers);
    let target = if by.engineer {
        match req.member.as_deref().unwrap_or("") {
            "" => {
                return answer(
                    StatusCode::BAD_REQUEST,
                    "MISSING_MEMBER",
                    "Engineer must specify target member",
                );
            }
            member if member != ENGINEER_ID && !person_exists(&state, member) => {
                return (StatusCode::NOT_FOUND, Json(ApiError::not_found("Member")))
                    .into_response();
            }
            member => member.to_string(),
        }
    } else {
        let old_pin = req.old_pin.as_deref().unwrap_or_default();
        if old_pin.is_empty() {
            return answer(
                StatusCode::BAD_REQUEST,
                "MISSING_OLD_PIN",
                "Current PIN is required",
            );
        }
        if let Err(why) = state.login.check(client, &by.sub, old_pin).await {
            if why == Refusal::Wrong {
                state.refusals.count(client.origin);
            }
            return refused(&why);
        }
        by.sub.clone()
    };
    // Hashing and the disk; it runs to its end also when the page goes away.
    let (pins, name, pin) = (
        Arc::clone(&state.pin_store),
        target.clone(),
        req.new_pin.clone(),
    );
    let set = tokio::task::spawn_blocking(move || pins.set(&name, &pin)).await;
    let failed: Option<String> = match set {
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some(e.to_string()),
        Err(e) => Some(e.to_string()),
    };
    if let Some(error) = failed {
        tracing::error!(%error, member = %target, "the PIN was not changed");
        return answer(
            StatusCode::INTERNAL_SERVER_ERROR,
            "IO_ERROR",
            "Failed to save PIN",
        );
    }
    tracing::info!(member = %target, by = %by.sub, "PIN changed, older logins ended");
    if target != by.sub {
        return StatusCode::OK.into_response();
    }
    match state.login.enter(client, &[target], &req.new_pin).await {
        Ok(entered) => state.door.answer(&headers, Ok(entered)),
        Err(why) => {
            // The PIN is changed all the same: this device logs in again.
            tracing::warn!(?why, "whoever changed their PIN was not let in anew");
            StatusCode::OK.into_response()
        }
    }
}
