//! `/api/lineup` (#58 design §7, Part C's page reads it): which band plays,
//! every band, and what whoever asks may do; `POST /api/lineup/switch` makes
//! another band play (`lineup_switch`). Anybody who is in; `?page=<id>` asks
//! whether that page plays (`page_plays`, #61 review I2). In legacy mode
//! the page learns there is no band from 204 No Content (no error status:
//! a browser logs every 4xx answer in its console, on every page load),
//! and a switch answers 404 `NOT_CONFIGURED`.

use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use iem_core::roster::Lineup;
use iem_core::{ApiError, LineupInfo, LineupRef, SwitchRequest};

use crate::AppState;
use crate::lineup_switch::{SwitchError, may_switch, switch_lineup_from};
use crate::roster_state::RosterState;
use crate::view::Viewer;

type Reject = (StatusCode, Json<ApiError>);

pub fn lineup_routes() -> Router<AppState> {
    Router::new()
        .route("/api/lineup", get(get_lineup))
        .route("/api/lineup/switch", post(post_switch))
}

fn reference(l: &Lineup) -> LineupRef {
    LineupRef {
        id: l.id.clone(),
        name: l.name.clone(),
    }
}

/// What `by` learns of `roster` and may do (pure).
pub fn lineup_info(roster: &RosterState, by: &Viewer) -> LineupInfo {
    let active = roster.lineup();
    LineupInfo {
        active: reference(active),
        lineups: roster.roster.lineups.iter().map(reference).collect(),
        playing: by.engineer || active.plays(&by.sub),
        leader: active.leads(&by.sub),
        can_switch: may_switch(&roster.roster, by),
    }
}

/// The answer to a switch that did not happen (yet): a refusal, or 202
/// `SWITCH_PENDING` for one that finishes once the engine answers.
pub fn reject(e: &SwitchError) -> Reject {
    let (status, code) = match e {
        SwitchError::NotConfigured => (StatusCode::NOT_FOUND, "NOT_CONFIGURED"),
        SwitchError::Unknown(_) => (StatusCode::NOT_FOUND, "UNKNOWN_LINEUP"),
        SwitchError::Forbidden => (StatusCode::FORBIDDEN, "FORBIDDEN"),
        SwitchError::Busy => (StatusCode::CONFLICT, "BUSY"),
        SwitchError::Same => (StatusCode::CONFLICT, "ALREADY_PLAYING"),
        SwitchError::NotSynced => (StatusCode::SERVICE_UNAVAILABLE, "ENGINE_UNAVAILABLE"),
        SwitchError::Io(_) => (StatusCode::INTERNAL_SERVER_ERROR, "IO_ERROR"),
        SwitchError::Engine(_) => (StatusCode::BAD_GATEWAY, "SWITCH_FAILED"),
        // Not refused: it finishes once the engine answers (#58 decision).
        SwitchError::Pending(_) => (StatusCode::ACCEPTED, "SWITCH_PENDING"),
    };
    (status, Json(ApiError::new(code, e.to_string())))
}

/// `GET /api/lineup`'s query: the page the asker looks at (#61 review I2).
#[derive(Debug, Default, serde::Deserialize)]
pub struct LineupQuery {
    #[serde(default)]
    pub page: Option<String>,
}

/// Whether the page `page` plays now, asked by `by` (pure; #61 review I2):
/// a person's page while that person plays in the band that plays; a page
/// the site has without a person (`exists`: `/engineer`, the translator's)
/// always. The asker's own page answers as without a page; another page is
/// asked about by the engineer only, who alone may open it (#61 second
/// review m1; anyone else: 403). A page the site lacks: 404.
pub fn page_plays(
    roster: &RosterState,
    by: &Viewer,
    page: &str,
    exists: bool,
) -> Result<bool, Reject> {
    if !(by.engineer || page == by.sub) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ApiError::new("FORBIDDEN", "not a page this login may open")),
        ));
    }
    if roster.roster.person(page).is_some() {
        Ok(roster.lineup().plays(page))
    } else if exists {
        Ok(true)
    } else {
        Err((StatusCode::NOT_FOUND, Json(ApiError::not_found("Member"))))
    }
}

/// `GET /api/lineup[?page=<id>]` → [`LineupInfo`] (`playing`: whether that
/// page's person plays, [`page_plays`]; without a page the asker's), or
/// 204 No Content on a site without a roster (legacy mode: the page stays
/// as it was before #58).
async fn get_lineup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<LineupQuery>,
) -> Result<Response, Reject> {
    let by = match crate::login::viewer(&state, &headers) {
        // A page of before the update: told that there are no bands it opens
        // its socket, also from the notice, and the close loads it anew.
        Err((StatusCode::SERVICE_UNAVAILABLE, _)) => {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        by => by?,
    };
    let Some(roster) = state.roster() else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let mut info = lineup_info(&roster, &by);
    if let Some(page) = query.page.as_deref() {
        let exists = state.page(page).is_some();
        info.playing = page_plays(&roster, &by, page, exists)?;
    }
    Ok(Json(info).into_response())
}

/// `POST /api/lineup/switch {"to": id}` → 204, or [`reject`]'s answer.
/// The switch runs on a task of its own: a client that goes away drops
/// this handler, never a switch half-way (#58 review).
async fn post_switch(
    State(state): State<AppState>,
    device: crate::audit::Device,
    headers: HeaderMap,
    Json(req): Json<SwitchRequest>,
) -> Result<StatusCode, Reject> {
    let by = crate::login::viewer(&state, &headers)?;
    let switch =
        tokio::spawn(async move { switch_lineup_from(&state, &req.to, &by, device).await });
    switch
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "the switch's task failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiError::new("SWITCH_FAILED", "the switch's task failed")),
            )
        })?
        .map_err(|e| reject(&e))?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests;
