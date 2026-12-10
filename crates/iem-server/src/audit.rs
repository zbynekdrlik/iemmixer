//! The audit log of mix changes (#153): who changed which mix setting,
//! when, with which login (a member's PIN or the engineer's), from which
//! device, and from what to what. Durable on the box (`store`), read by the
//! engineer through `GET /api/audit`.
//!
//! Every change is attributed where the login is known: [`AppState::apply`]
//! (the mixer socket, the preset and history ramp, Mute All) reads the fields
//! its commands touch from the mirror before and after; an `ImportState`
//! (backup restore, roster) is compared field by field
//! ([`AppState::audit_import`]); a band switch is one `lineup` entry; a
//! successful login is one `login` entry. The [`Recorder`] coalesces a
//! gesture into one entry; a 250 ms tick writes what is due through
//! `spawn_blocking`.
//!
//! The device: the client's address and LAN/tunnel origin as the login
//! guard decides them (`CF-Connecting-IP` counts only from this host), the
//! network mode, the browser's User-Agent and a per-browser id kept in the
//! `iemdev` cookie ([`device_cookie`]). Addresses stay on the box (P6).

mod fields;
mod recorder;
mod store;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use iem_core::ApiError;
use iem_engine_proto::MixState;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use fields::{Key, diff, touched};
pub use recorder::{QUIET, Recorder};
pub use store::{AuditStore, KEEP_DAYS, MAX_DAY_BYTES, MAX_LIMIT, Query as AuditQuery};

use crate::AppState;
use crate::site_view::Page;

/// The cookie that names a browser.
pub const DEVICE_COOKIE: &str = "iemdev";

/// How long the browser keeps it: 400 days, the most browsers allow.
const DEVICE_COOKIE_MAX_AGE: u64 = 34_560_000;

/// A User-Agent is kept up to this many characters.
const MAX_AGENT: usize = 200;

/// How often due entries are written.
const FLUSH_EVERY: Duration = Duration::from_millis(250);

/// The route of the read.
pub const PATH: &str = "/api/audit";

/// Which door a change came through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    /// A command on the mixer page's socket.
    Ws,
    /// A preset loaded.
    Preset,
    /// A history entry restored.
    Snapshot,
    MuteAll,
    /// A backup restored.
    Restore,
    /// The band switched.
    Lineup,
    /// The server put a roster into the states.
    Roster,
    Login,
}

/// The device a request came from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Device {
    /// The client's address as the server trusts it.
    pub addr: Option<String>,
    /// `lan` or `tunnel`.
    pub origin: Option<String>,
    /// `local` or `remote` (the page's network mode).
    pub network: Option<String>,
    pub agent: Option<String>,
    /// The browser's [`DEVICE_COOKIE`].
    pub id: Option<String>,
}

/// Who made a change.
#[derive(Debug, Clone, PartialEq)]
pub struct Actor {
    /// The login's subject (`server` for the server's own changes).
    pub sub: String,
    /// The engineer's login (also for an engineer on a member's page).
    pub engineer: bool,
    pub via: Via,
    /// What a gesture's commands share: the socket's session, or one id per
    /// HTTP action.
    pub ctx: u64,
    /// The mixer socket's session.
    pub session: Option<u64>,
    pub device: Device,
}

impl Actor {
    /// A login's action through an HTTP route: a context of its own.
    pub fn http(state: &AppState, viewer: &crate::view::Viewer, via: Via, device: Device) -> Self {
        Self {
            sub: viewer.sub.clone(),
            engineer: viewer.engineer,
            via,
            ctx: state.next_session(),
            session: None,
            device,
        }
    }

    /// The server's own change.
    pub fn server(state: &AppState, via: Via) -> Self {
        Self {
            sub: "server".into(),
            engineer: false,
            via,
            ctx: state.next_session(),
            session: None,
            device: Device::default(),
        }
    }
}

#[cfg(test)]
impl Actor {
    /// A test's actor: `sub`'s socket session `ctx`.
    pub fn test(sub: &str, engineer: bool, ctx: u64) -> Self {
        Self {
            sub: sub.into(),
            engineer,
            via: Via::Ws,
            ctx,
            session: Some(ctx),
            device: Device::default(),
        }
    }
}

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix ms of the first change.
    pub ts_ms: i64,
    /// Unix ms of the last change it coalesces.
    pub last_ms: i64,
    pub via: Via,
    pub sub: String,
    pub engineer: bool,
    pub session: Option<u64>,
    /// The page the change came from.
    pub page: Option<String>,
    /// Who wears the changed mix in the band that played.
    pub person: Option<String>,
    pub lineup: Option<String>,
    pub control: String,
    pub old: Value,
    pub new: Value,
    pub device: Device,
}

/// The recorder, the files, and the device of each mixer session.
pub struct Audit {
    pub recorder: Recorder,
    pub store: Arc<AuditStore>,
    devices: Mutex<HashMap<u64, Device>>,
}

impl Audit {
    pub fn new(config_dir: &std::path::Path) -> Self {
        Self {
            recorder: Recorder::default(),
            store: Arc::new(AuditStore::new(config_dir)),
            devices: Mutex::default(),
        }
    }

    fn devices(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Device>> {
        self.devices.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The mixer session `session` runs on `device`.
    pub fn connected(&self, session: u64, device: Device) {
        self.devices().insert(session, device);
    }

    /// Who sends a command on the mixer session `session`.
    pub fn ws_actor(&self, session: u64, viewer: &crate::view::Viewer) -> Actor {
        Actor {
            sub: viewer.sub.clone(),
            engineer: viewer.engineer,
            via: Via::Ws,
            ctx: session,
            session: Some(session),
            device: self.devices().get(&session).cloned().unwrap_or_default(),
        }
    }
}

/// Whether `id` is a device id this server makes (32 lower-case hex).
pub fn valid_device_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The request's device id, from its [`DEVICE_COOKIE`].
pub fn device_id(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, v)| *k == DEVICE_COOKIE && valid_device_id(v))
        .map(|(_, v)| v.to_string())
}

/// Gives a browser that has no [`DEVICE_COOKIE`] one: the request carries
/// it from here on (so its own change is attributed), the response sets it.
pub async fn device_cookie(mut req: Request, next: Next) -> Response {
    if device_id(req.headers()).is_some() {
        return next.run(req).await;
    }
    let id = crate::talk::new_talk_id();
    if let Ok(v) = HeaderValue::from_str(&format!("{DEVICE_COOKIE}={id}")) {
        req.headers_mut().append(header::COOKIE, v);
    }
    let mut res = next.run(req).await;
    let set = format!(
        "{DEVICE_COOKIE}={id}; Path=/; Max-Age={DEVICE_COOKIE_MAX_AGE}; HttpOnly; SameSite=Lax"
    );
    if let Ok(v) = HeaderValue::from_str(&set) {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
    res
}

/// The client's address and origin: `CF-Connecting-IP` only from this host
/// (the tunnel connector), as the login guard decides it, but never reduced.
pub fn client_addr(state: &AppState, peer: IpAddr, headers: &HeaderMap) -> (IpAddr, &'static str) {
    let peer = peer.to_canonical();
    if state.login_guard.is_host(peer)
        && let Some(ip) = headers
            .get("cf-connecting-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<IpAddr>().ok())
    {
        return (ip, "tunnel");
    }
    (peer, "lan")
}

impl FromRequestParts<AppState> for Device {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let headers = &parts.headers;
        // The server's `ConnectInfo`; a test router's `MockConnectInfo`.
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0)
            .or_else(|| {
                parts
                    .extensions
                    .get::<axum::extract::connect_info::MockConnectInfo<SocketAddr>>()
                    .map(|c| c.0)
            });
        let (addr, origin) = match peer {
            Some(peer) => {
                let (ip, origin) = client_addr(state, peer.ip(), headers);
                (Some(ip.to_string()), Some(origin.to_string()))
            }
            None => (None, None),
        };
        let network = {
            let config = state.config.read().await;
            crate::routes::detect_network_mode(headers, &config.local_public_ip)
        };
        let agent = headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(|a| a.chars().take(MAX_AGENT).collect());
        Ok(Self {
            addr,
            origin,
            network: Some(network),
            agent,
            id: device_id(headers),
        })
    }
}

impl AppState {
    /// The person who wears `key`'s mix in the active band, and that band.
    fn audit_context(&self, keys: &[&Key]) -> (Vec<Option<String>>, Option<String>) {
        let site = self.site();
        let people = keys
            .iter()
            .map(|k| {
                let mix = k.mix()?;
                site.as_ref()?.member_of_mix(mix).map(|m| m.id.clone())
            })
            .collect();
        let lineup = self.roster().map(|r| r.lineup().id.clone());
        (people, lineup)
    }

    /// Notes `actor`'s changes of `keys` (old and new values in the same
    /// order) from `page`, coalesced by the actor's context.
    pub fn audit_changes(
        &self,
        actor: &Actor,
        page: Option<&Page>,
        changes: Vec<(Key, Value, Value)>,
    ) {
        if changes.is_empty() {
            return;
        }
        let keys: Vec<&Key> = changes.iter().map(|(k, ..)| k).collect();
        let (people, lineup) = self.audit_context(&keys);
        let ts_ms = Timestamp::now().as_millisecond();
        let now = Instant::now();
        let coalesce = !matches!(actor.via, Via::Restore | Via::Roster);
        for ((key, old, new), person) in changes.into_iter().zip(people) {
            let entry = Entry {
                ts_ms,
                last_ms: ts_ms,
                via: actor.via,
                sub: actor.sub.clone(),
                engineer: actor.engineer,
                session: actor.session,
                page: page.map(|p| p.id.clone()),
                person,
                lineup: lineup.clone(),
                control: key.control(),
                old,
                new,
                device: actor.device.clone(),
            };
            if coalesce {
                self.audit.recorder.note(actor.ctx, entry, now);
            } else {
                self.audit.recorder.now(entry);
            }
        }
    }

    /// Notes one entry as it is (a login, a band switch).
    pub fn audit_event(
        &self,
        actor: &Actor,
        person: Option<String>,
        control: &str,
        old: Value,
        new: Value,
    ) {
        let ts_ms = Timestamp::now().as_millisecond();
        self.audit.recorder.now(Entry {
            ts_ms,
            last_ms: ts_ms,
            via: actor.via,
            sub: actor.sub.clone(),
            engineer: actor.engineer,
            session: actor.session,
            page: None,
            person,
            lineup: self.roster().map(|r| r.lineup().id.clone()),
            control: control.to_string(),
            old,
            new,
            device: actor.device.clone(),
        });
    }

    /// The running state, to compare an import against
    /// ([`AppState::audit_import`]).
    pub fn audit_before(&self) -> MixState {
        self.engine.mirror().state.clone()
    }

    /// Notes every field an import changed: `before` against the mirror now.
    pub fn audit_import(&self, actor: &Actor, before: &MixState) {
        let changes = diff(before, &self.engine.mirror().state);
        tracing::info!(via = ?actor.via, sub = %actor.sub, fields = changes.len(), "audit: an import's changes noted");
        self.audit_changes(actor, None, changes);
    }

    /// Writes `entries` off the async path.
    pub async fn audit_write(&self, entries: Vec<Entry>) {
        if entries.is_empty() {
            return;
        }
        let store = Arc::clone(&self.audit.store);
        let today = store::day_of(Timestamp::now().as_millisecond());
        let n = entries.len();
        match tokio::task::spawn_blocking(move || store.append(&entries, today)).await {
            Ok(Ok(stored)) => tracing::debug!(entries = n, stored, "audit: written"),
            Ok(Err(e)) => tracing::error!(entries = n, error = %e, "audit: writing failed"),
            Err(e) => tracing::error!(entries = n, error = %e, "audit: the writer's task failed"),
        }
    }

    /// Writes what a session that ended left pending.
    pub fn audit_end(&self, session: u64) {
        self.audit.devices().remove(&session);
        let entries = self.audit.recorder.end(session);
        if entries.is_empty() {
            return;
        }
        let s = self.clone();
        tokio::spawn(async move { s.audit_write(entries).await });
    }

    /// Writes everything noted (the server stops; tests).
    pub async fn audit_flush(&self) {
        let entries = self.audit.recorder.all();
        self.audit_write(entries).await;
    }
}

/// Writes due entries every [`FLUSH_EVERY`].
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(FLUSH_EVERY);
        loop {
            tick.tick().await;
            let due = state.audit.recorder.due(Instant::now());
            state.audit_write(due).await;
        }
    });
}

type Reject = (StatusCode, Json<ApiError>);

/// `GET /api/audit?person=&control=&from=&to=&limit=` (engineer only):
/// newest first.
async fn get_audit(
    State(state): State<AppState>,
    Query(q): Query<AuditQuery>,
    headers: HeaderMap,
) -> Result<Json<Vec<Entry>>, Reject> {
    let claims = crate::routes::require_engineer(&state, &headers).await?;
    // What is still being coalesced is written first, so a read sees it.
    state.audit_flush().await;
    let store = Arc::clone(&state.audit.store);
    let query = q.clone();
    let found = tokio::task::spawn_blocking(move || store.query(&query))
        .await
        .map_err(|e| failed(&e))?
        .map_err(|e| failed(&e))?;
    tracing::info!(sub = %claims.sub, ?q, found = found.len(), "audit read");
    Ok(Json(found))
}

fn failed(e: &dyn std::fmt::Display) -> Reject {
    tracing::error!(error = %e, "audit: the read failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ApiError::new("AUDIT_ERROR", "reading the audit log failed")),
    )
}

/// Routes owned by this module.
pub fn audit_routes() -> Router<AppState> {
    Router::new().route(PATH, get(get_audit))
}

#[cfg(test)]
mod tests;
