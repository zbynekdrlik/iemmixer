//! `/ws/{page}` — the mixer page's WebSocket (UI protocol v3). The first message is the hello; then the page's state from the
//! mirror, pins and hides, solo, alerts, network mode and tunnel status.
//! Commands become engine requests (tagged with this session as their
//! origin); engine deltas become UI updates for every other session on the
//! same page; meters arrive every 100 ms. A client silent for
//! [`ws_alive::SILENT_FOR`] (no command, no pong to the session's pings) is
//! gone, and its session ends; every send is bounded (`ws_alive`, #10).

use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use axum::{
    Json,
    extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use iem_core::{ApiError, ClientMsg, MIN_CLIENT_PROTO, ServerMsg, UI_PROTO};
use iem_engine_proto::{Change, Cmd, EqTarget, MixId, Source};
use tokio::sync::{broadcast, mpsc};

use crate::engine::client::EngineEvent;
use crate::site_view::Page;
use crate::view::{self, Viewer};
use crate::ws_alive::{self, Due};
use crate::{AppState, To};

/// Close code telling a page without a (current) protocol to reload.
pub const CLOSE_RELOAD: u16 = 4001;
/// Close code of a person's page after the band was switched or the roster
/// changed (#58; 4002 is `ws_alive::CLOSE_SILENT`): the page reads
/// `/api/lineup` and connects again, or shows which band plays. Never a
/// reload.
pub const CLOSE_LINEUP: u16 = 4003;
/// The close of a session whose token was ended (a PIN change, #72): the
/// page forgets its token and opens the login.
pub const CLOSE_SIGNED_OUT: u16 = 4004;

/// Query parameters of the page and media sockets.
#[derive(Debug, serde::Deserialize)]
pub struct WsQuery {
    pub token: Option<String>,
    #[serde(default)]
    pub proto: Option<u16>,
    #[serde(default)]
    pub talk: Option<String>,
    /// `/ws/audio`: `1` asks for the listen probe (`listen_ws::asks_for_probe`).
    #[serde(default)]
    pub hil: Option<u8>,
}

type Reject = (StatusCode, Json<ApiError>);

/// The token's claims if present, valid and unexpired.
pub fn claims_of(token: Option<&str>, secret: &str) -> Result<iem_core::AuthClaims, Reject> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    claims_at(token, secret, now)
}

/// [`claims_of`] at the Unix time `now` (seconds): a token is valid through
/// the second of its `exp`.
pub fn claims_at(
    token: Option<&str>,
    secret: &str,
    now: u64,
) -> Result<iem_core::AuthClaims, Reject> {
    let token = token.ok_or((StatusCode::UNAUTHORIZED, Json(ApiError::unauthorized())))?;
    let claims = crate::auth::extract_claims(token, secret)
        .ok_or((StatusCode::UNAUTHORIZED, Json(ApiError::unauthorized())))?;
    if claims.exp < now {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(ApiError::new("TOKEN_EXPIRED", "Token has expired")),
        ));
    }
    Ok(claims)
}

/// Whether a connection with these claims may open `page`: its own member
/// page, or any page for the engineer (member-less pages are the engineer's).
pub fn may_open(claims: &iem_core::AuthClaims, page: &Page) -> bool {
    claims.engineer || (page.member.as_deref() == Some(claims.sub.as_str()))
}

/// Whether a client speaking `proto` is served.
pub fn proto_ok(proto: u16) -> bool {
    (MIN_CLIENT_PROTO..=UI_PROTO).contains(&proto)
}

pub async fn ws_mixer(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Path(page_id): Path<String>,
    Query(query): Query<WsQuery>,
    device: crate::audit::Device,
    headers: axum::http::HeaderMap,
) -> Result<impl IntoResponse, Reject> {
    let (claims, network_mode) = {
        let config = state.config.read().await;
        let claims = claims_of(query.token.as_deref(), &config.jwt_secret)?;
        (
            claims,
            crate::routes::detect_network_mode(&headers, &config.local_public_ip),
        )
    };
    if !crate::auth::subject_known(&state, &claims) {
        tracing::warn!(page = %page_id, "WS denied: the token's person is no longer in the roster");
        return Err(crate::auth::subject_gone());
    }
    if !claims.engineer && claims.sub != page_id {
        tracing::warn!(page = %page_id, sub = %claims.sub, "WS denied: cross-member access");
        return Err((
            StatusCode::FORBIDDEN,
            Json(ApiError::new(
                "FORBIDDEN",
                "Access denied to this member's mixer",
            )),
        ));
    }
    let page = state
        .page(&page_id)
        .ok_or((StatusCode::NOT_FOUND, Json(ApiError::not_found("Member"))))?;
    if !may_open(&claims, &page) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ApiError::new("FORBIDDEN", "This page is the engineer's")),
        ));
    }
    let viewer = Viewer {
        sub: claims.sub.clone(),
        engineer: claims.engineer,
    };
    let proto = query.proto;
    Ok(ws.on_upgrade(move |socket| async move {
        match proto {
            Some(p) => {
                let conn = Conn {
                    viewer,
                    claims,
                    network_mode,
                    device,
                };
                session(socket, state, page, conn, p).await;
            }
            None => {
                tracing::info!(page = %page.id, "WS without a protocol: asking the page to reload");
                close_reload(socket).await;
            }
        }
    }))
}

async fn close_reload(mut socket: WebSocket) {
    let close = Message::Close(Some(CloseFrame {
        code: CLOSE_RELOAD,
        reason: "reload".into(),
    }));
    // Bounded like every send of a session (`ws_alive`, #10).
    let _ = ws_alive::within(ws_alive::CLOSE_WITHIN, socket.send(close)).await;
}

fn text(msg: &ServerMsg) -> Message {
    Message::Text(serde_json::to_string(msg).unwrap_or_default().into())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The page's full state now.
fn full_state(state: &AppState, page: &Page, viewer: &Viewer) -> ServerMsg {
    match state.site() {
        Some(site) => view::state_msg(
            &site,
            &state.engine.mirror(),
            page,
            viewer,
            state.engine.connected(),
        ),
        None => ServerMsg::State {
            channels: Vec::new(),
            connected: false,
            global_level_db: None,
            global_muted: None,
            mix: Some(page.mix.0.clone()),
            stems_level_db: None,
            stems_muted: None,
            group: None,
        },
    }
}

/// The page's solo as `viewer` gets it: only the inputs they see
/// (`view::soloed_seen`, #58 review); every id while there is no site view.
fn solo_msg(state: &AppState, page: &Page, viewer: &Viewer) -> ServerMsg {
    // The site view first: it may read the mirror itself (never two reads
    // of that lock at once on one thread).
    let site = state.site();
    let mirror = state.engine.mirror();
    let sources = mirror.solo(&page.mix);
    let soloed = match site {
        Some(site) => view::soloed_seen(&site, viewer, sources),
        None => sources.iter().map(ToString::to_string).collect(),
    };
    ServerMsg::SoloUpdate { soloed }
}

fn customization_msg(state: &AppState, page: &Page) -> ServerMsg {
    let (pinned, hidden) = match page
        .member
        .as_deref()
        .map(|m| state.band().customization(m))
    {
        Some(Ok(c)) => (
            c.pinned.iter().map(ToString::to_string).collect(),
            c.hidden.iter().map(ToString::to_string).collect(),
        ),
        Some(Err(e)) => {
            tracing::error!(page = %page.id, error = %e, "pins and hides unreadable");
            (Vec::new(), Vec::new())
        }
        None => (Vec::new(), Vec::new()),
    };
    ServerMsg::CustomizationUpdate { pinned, hidden }
}

/// The alert catch-up a connection gets: every active alert on the
/// engineer's page, a member's own alert on their page.
pub fn alert_catchup(
    active: &std::collections::HashMap<String, (String, String)>,
    page: &str,
) -> Option<ServerMsg> {
    if page == crate::pin_store::ENGINEER_ID {
        if active.is_empty() {
            return None;
        }
        let mut alerts: Vec<iem_core::AlertInfo> = active
            .values()
            .map(|(from_member, from_name)| iem_core::AlertInfo {
                from_member: from_member.clone(),
                from_name: from_name.clone(),
            })
            .collect();
        alerts.sort_by(|a, b| a.from_member.cmp(&b.from_member));
        Some(ServerMsg::ActiveAlerts { alerts })
    } else if active.contains_key(page) {
        Some(ServerMsg::EngineerAlert {
            from_member: page.to_string(),
            from_name: String::new(),
        })
    } else {
        None
    }
}

/// What a mixer session does when the band was switched or the roster
/// changed (#58).
#[derive(Debug, Clone, PartialEq)]
pub enum OnLineup {
    /// A person's page hears which band plays (these messages:
    /// [`ServerMsg::LineupChanged`]), then closes with [`CLOSE_LINEUP`]:
    /// whether they play, on which set, and under which names is the new
    /// band's.
    Close(Vec<ServerMsg>, CloseFrame),
    /// The engineer's page and a page without a person stay: they hear
    /// which band plays, then get their names and pins and hides again, the
    /// new band's.
    Refresh(Vec<ServerMsg>),
}

/// The band that plays as the pages hear of it (#58); none in legacy mode.
fn lineup_msg(state: &AppState) -> Option<ServerMsg> {
    let roster = state.roster()?;
    let active = roster.lineup();
    Some(ServerMsg::LineupChanged(iem_core::LineupRef {
        id: active.id.clone(),
        name: active.name.clone(),
    }))
}

/// [`OnLineup`] for a session on `page`.
pub fn on_lineup(state: &AppState, page: &Page, viewer: &Viewer) -> OnLineup {
    let person = page
        .member
        .as_deref()
        .is_some_and(|m| m != crate::pin_store::ENGINEER_ID);
    let mut msgs: Vec<ServerMsg> = lineup_msg(state).into_iter().collect();
    if person {
        OnLineup::Close(
            msgs,
            CloseFrame {
                code: CLOSE_LINEUP,
                reason: "lineup".into(),
            },
        )
    } else {
        msgs.push(full_state(state, page, viewer));
        msgs.push(customization_msg(state, page));
        OnLineup::Refresh(msgs)
    }
}

/// What a session on `page` sends first after the hello: in roster mode
/// the band that plays (#61 second review m2: the page's badge and switch
/// follow its socket's band, even when its read of the band failed or a
/// switch came between that read and the socket), then the page's state,
/// pins and hides, solo, and its alert catch-up.
pub fn opening(state: &AppState, page: &Page, viewer: &Viewer) -> Vec<ServerMsg> {
    let mut first: Vec<ServerMsg> = lineup_msg(state).into_iter().collect();
    first.extend([
        full_state(state, page, viewer),
        customization_msg(state, page),
        solo_msg(state, page, viewer),
    ]);
    if let Some(m) = alert_catchup(&lock(&state.alerts), &page.id) {
        first.push(m);
    }
    first
}

/// Whether an app event for `to` goes to this connection.
pub fn addressed(to: &To, page: &str, session: u64) -> bool {
    match to {
        To::All => true,
        To::Page(p) => p == page,
        To::Session(s) => *s == session,
    }
}

/// Who opened a mixer socket, and from where.
struct Conn {
    viewer: Viewer,
    claims: iem_core::AuthClaims,
    network_mode: String,
    device: crate::audit::Device,
}

async fn session(mut socket: WebSocket, state: AppState, page: Page, conn: Conn, proto: u16) {
    let Conn {
        viewer,
        claims,
        network_mode,
        device,
    } = conn;
    let session = state.next_session();
    tracing::info!(
        page = %page.id,
        session,
        network_mode = %network_mode,
        sub = %viewer.sub,
        engineer = viewer.engineer,
        addr = device.addr.as_deref().unwrap_or("-"),
        origin = device.origin.as_deref().unwrap_or("-"),
        agent = device.agent.as_deref().unwrap_or("-"),
        device = device.id.as_deref().unwrap_or("-"),
        "WebSocket connected"
    );
    let hello = ServerMsg::Hello {
        proto: UI_PROTO,
        build: iem_core::VERSION.to_string(),
        min_client_proto: MIN_CLIENT_PROTO,
    };
    if !ws_alive::send(socket.send(text(&hello))).await {
        return;
    }
    if !proto_ok(proto) {
        tracing::info!(page = %page.id, proto, "WS protocol out of range: the page reloads");
        close_reload(socket).await;
        return;
    }
    // Removed again by `cleanup` (`AppState::audit_end`).
    state.audit.connected(session, device);
    let mut engine_rx = state.engine.subscribe();
    let mut meters_rx = state.meters_tx.subscribe();
    let mut app_rx = state.event_tx.subscribe();
    let mut lineup_rx = state.lineup_tx.subscribe();
    lock(&state.solo).connected(&page.mix.0);

    let mut first = opening(&state, &page, &viewer);
    first.push(ServerMsg::NetworkMode { mode: network_mode });
    first.push(crate::tunnel_watch::current_status_msg(&state).await);
    for m in &first {
        if !ws_alive::send(socket.send(text(m))).await {
            cleanup(&state, &page, session);
            return;
        }
    }

    // Commands run one at a time in their own task, so a slow engine never
    // stops meters and updates.
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<ServerMsg>();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<ClientMsg>();
    let worker = {
        let (state, page, viewer) = (state.clone(), page.clone(), viewer.clone());
        tokio::spawn(async move {
            while let Some(msg) = cmd_rx.recv().await {
                handle(&state, session, &page, &viewer, msg, &out_tx).await;
            }
        })
    };

    // A client that answers nothing for `ws_alive::SILENT_FOR` is gone
    // (#10): pinged, it answers by itself when it is there.
    let mut alive = ws_alive::Keepalive::default();
    loop {
        let out: Vec<ServerMsg> = tokio::select! {
            msg = socket.recv() => {
                if matches!(msg, Some(Ok(_))) {
                    alive.heard();
                }
                match msg {
                    Some(Ok(Message::Text(t))) => {
                        match serde_json::from_str::<ClientMsg>(&t) {
                            Ok(cmd) => {
                                let _ = cmd_tx.send(cmd);
                            }
                            Err(e) => tracing::warn!(page = %page.id, error = %e, "unreadable WS command"),
                        }
                        Vec::new()
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => Vec::new(),
                }
            },
            due = alive.due() => match due {
                Due::Gone(silent) => {
                    tracing::warn!(page = %page.id, session, silent_s = silent.as_secs(), "WebSocket client silent: closing");
                    let _ = ws_alive::within(ws_alive::CLOSE_WITHIN, socket.send(ws_alive::silent_close())).await;
                    break;
                }
                Due::Ping => {
                    // A token a PIN change (or a removal) ended ends its open
                    // session too (#72): the page reloads and logs in again.
                    if !crate::auth::subject_known(&state, &claims) {
                        tracing::info!(page = %page.id, session, "WebSocket token ended: closing");
                        let close = Message::Close(Some(CloseFrame {
                            code: CLOSE_SIGNED_OUT,
                            reason: "signed out".into(),
                        }));
                        let _ = ws_alive::within(ws_alive::CLOSE_WITHIN, socket.send(close)).await;
                        break;
                    }
                    if !ws_alive::send(socket.send(ws_alive::ping())).await {
                        break;
                    }
                    Vec::new()
                }
            },
            ev = engine_rx.recv() => match ev {
                Ok(ev) => engine_event(&state, session, &page, &viewer, ev),
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(page = %page.id, skipped = n, "engine events lagged: full state");
                    vec![full_state(&state, &page, &viewer), solo_msg(&state, &page, &viewer)]
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            m = meters_rx.recv() => match m {
                Ok(merged) => meters_msg(&state, &page, &viewer, &merged).into_iter().collect(),
                Err(broadcast::error::RecvError::Lagged(_)) => Vec::new(),
                Err(broadcast::error::RecvError::Closed) => break,
            },
            ev = app_rx.recv() => match ev {
                Ok((to, msg)) if addressed(&to, &page.id, session) => vec![msg],
                Ok(_) => Vec::new(),
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(page = %page.id, skipped = n, "app events lagged");
                    Vec::new()
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            ev = lineup_rx.recv() => match ev {
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    match on_lineup(&state, &page, &viewer) {
                        OnLineup::Close(told, frame) => {
                            tracing::info!(page = %page.id, session, "the band changed: closing the page (4003)");
                            // Which band plays, before the close.
                            for m in &told {
                                if !ws_alive::send(socket.send(text(m))).await {
                                    break;
                                }
                            }
                            let close = socket.send(Message::Close(Some(frame)));
                            let _ = ws_alive::within(ws_alive::CLOSE_WITHIN, close).await;
                            break;
                        }
                        OnLineup::Refresh(msgs) => msgs,
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            Some(m) = out_rx.recv() => vec![m],
        };
        let mut failed = false;
        for m in &out {
            if !ws_alive::send(socket.send(text(m))).await {
                failed = true;
                break;
            }
        }
        if failed {
            break;
        }
    }
    worker.abort();
    cleanup(&state, &page, session);
    tracing::info!(page = %page.id, session, "WebSocket disconnected");
}

fn cleanup(state: &AppState, page: &Page, session: u64) {
    state.audit_end(session);
    lock(&state.solo).disconnected(&page.mix.0, Instant::now());
    if lock(&state.talk).release(session) {
        state.broadcast(To::All, ServerMsg::EngineerTalking { active: false });
    }
}

/// The meters `page` shows `viewer`: no input they do not see
/// (`view::shows_input`, #58 review); mixes and the stems strip as before.
fn meters_msg(
    state: &AppState,
    page: &Page,
    viewer: &Viewer,
    merged: &crate::meters::Merged,
) -> Option<ServerMsg> {
    let site = state.site()?;
    let topo = state.engine.mirror().topology.clone()?;
    let mut meters = crate::meters::page_meters(merged, &topo, page, site.group.as_ref());
    meters.retain(|id, _| site.input(id).is_none() || view::shows_input(&site, viewer, id));
    Some(ServerMsg::Meters { meters })
}

/// The UI messages one engine event produces for this connection.
fn engine_event(
    state: &AppState,
    session: u64,
    page: &Page,
    viewer: &Viewer,
    ev: EngineEvent,
) -> Vec<ServerMsg> {
    match ev {
        EngineEvent::Connected => vec![
            ServerMsg::ConnectionChanged { connected: true },
            full_state(state, page, viewer),
        ],
        EngineEvent::Disconnected => vec![ServerMsg::ConnectionChanged { connected: false }],
        // A person's page about to close (#58 review): never the next band's
        // values.
        EngineEvent::Reset | EngineEvent::Changed { .. } if closing(state, page) => Vec::new(),
        EngineEvent::Reset => vec![
            full_state(state, page, viewer),
            solo_msg(state, page, viewer),
        ],
        EngineEvent::Changed { origin, changes } => {
            let Some(site) = state.site() else {
                return Vec::new();
            };
            let mut out = if origin == Some(session) {
                own_echo_seen(&site, &state.engine.mirror(), page, viewer, &changes)
            } else {
                view::updates_seen(&site, &state.engine.mirror(), page, viewer, &changes)
            };
            if viewer.engineer {
                out.extend(crate::console::input_updates(&site, &changes));
            }
            out
        }
        EngineEvent::Meters(_) | EngineEvent::Status(_) | EngineEvent::Alarm(_) => Vec::new(),
    }
}

/// Whether `page` is a person's page that hears nothing of the engine now
/// (#58 review): a switch runs (its import may already be in), or the
/// active lineup no longer gives the page as it is (its socket closes with
/// [`CLOSE_LINEUP`]). The engineer's and the other mixes' pages stay: they
/// get their state again after a switch ([`on_lineup`]). Asked only for an
/// event the page then drops: one dropped while frozen makes the thaw
/// announce the band (`AppState::frozen_for_page`, #58 fifth review).
fn closing(state: &AppState, page: &Page) -> bool {
    let person = page
        .member
        .as_deref()
        .is_some_and(|m| m != crate::pin_store::ENGINEER_ID);
    person && (state.frozen_for_page() || state.page(&page.id).as_ref() != Some(page))
}

/// What a session hears back from its own change: nothing (it applied the
/// change optimistically), except the channel mutes a solo change shows (the
/// mask is the server's view; the page cannot know every level's own mute),
/// on the channels the session's `viewer` sees.
pub fn own_echo_seen(
    site: &crate::site_view::SiteView,
    mirror: &crate::engine::mirror::Mirror,
    page: &Page,
    viewer: &Viewer,
    changes: &[Change],
) -> Vec<ServerMsg> {
    let solo: Vec<Change> = changes
        .iter()
        .filter(|c| matches!(c, Change::Solo { .. }))
        .cloned()
        .collect();
    view::updates_seen(site, mirror, page, viewer, &solo)
        .into_iter()
        .filter(|m| matches!(m, ServerMsg::ChannelUpdate { .. }))
        .collect()
}

/// Whether `cmd` persistently changes the mix of `mix`'s page (the daily
/// auto-snapshot is taken before such a change).
pub fn changes_mix(cmd: &Cmd, mix: &MixId) -> bool {
    match cmd {
        Cmd::SetLevel { mix: m, .. }
        | Cmd::SetMix { mix: m, .. }
        | Cmd::SetGroup { mix: m, .. }
        | Cmd::SetLimiter { mix: m, .. } => m == mix,
        Cmd::SetEq { target, .. } => match target {
            EqTarget::Mix(m) | EqTarget::Group { mix: m, .. } => m == mix,
            EqTarget::Input(_) => false,
        },
        Cmd::Batch { ops } => ops.iter().any(|c| changes_mix(c, mix)),
        _ => false,
    }
}

/// One UI command.
pub(crate) async fn handle(
    state: &AppState,
    session: u64,
    page: &Page,
    viewer: &Viewer,
    msg: ClientMsg,
    out: &mpsc::UnboundedSender<ServerMsg>,
) {
    let site = state.site();
    let send = |m: ServerMsg| {
        let _ = out.send(m);
    };
    match &msg {
        ClientMsg::UpdateCustomization { pinned, hidden } => {
            let (Some(member), Some(site)) = (page.member.as_deref(), site.as_deref()) else {
                return;
            };
            let known = |ids: &[String]| -> (Vec<String>, Vec<Source>) {
                ids.iter()
                    .filter_map(|id| view::source(site, page, id).map(|s| (id.clone(), s)))
                    .unzip()
            };
            let (pinned_ids, pinned_src) = known(pinned);
            let (hidden_ids, hidden_src) = known(hidden);
            // Another band's page would write into this band's files.
            if let Err(e) = state.may_change(page) {
                tracing::warn!(page = %page.id, error = %e, "pins and hides refused");
                return;
            }
            if let Err(e) = state
                .band()
                .save_customization(member, pinned_src, hidden_src)
            {
                tracing::error!(%member, error = %e, "saving pins and hides failed");
                return;
            }
            state.broadcast(
                To::Page(page.id.clone()),
                ServerMsg::CustomizationUpdate {
                    pinned: pinned_ids,
                    hidden: hidden_ids,
                },
            );
        }
        ClientMsg::GetEqParams { target } => {
            let Some(site) = site else { return };
            match view::eq_params_msg(&site, &state.engine.mirror(), page, viewer, target) {
                Ok(m) => send(m),
                Err(e) => {
                    tracing::warn!(page = %page.id, %target, error = %e, "EQ request refused")
                }
            }
        }
        ClientMsg::GetLimiterParams => {
            let active = state.active_seconds(&page.mix);
            send(view::limiter_msg(&state.engine.mirror(), page, active));
        }
        ClientMsg::GetConsole => {
            if viewer.engineer
                && let Some(site) = site
            {
                send(ServerMsg::Console(crate::console::console_info(
                    state, &site,
                )));
            }
        }
        ClientMsg::CallEngineer => crate::console::call_engineer(state, page).await,
        ClientMsg::ClearAlert => crate::console::clear_alert(state, page),
        ClientMsg::TalkStart => {
            if !viewer.engineer {
                return;
            }
            let got = lock(&state.talk).acquire(
                session,
                &viewer.sub,
                crate::talk::new_talk_id(),
                Instant::now(),
            );
            match got {
                Ok(talk_id) => {
                    send(ServerMsg::TalkAcquired { talk_id });
                    state.broadcast(To::All, ServerMsg::EngineerTalking { active: true });
                }
                Err(holder) => send(ServerMsg::TalkBusy { holder }),
            }
        }
        ClientMsg::TalkStop => {
            if lock(&state.talk).release(session) {
                send(ServerMsg::TalkReleased);
                state.broadcast(To::All, ServerMsg::EngineerTalking { active: false });
            }
        }
        ClientMsg::ListenStart { .. } | ClientMsg::ListenStop => {}
        _ => {
            let Some(site) = site else {
                tracing::warn!(page = %page.id, "command before the engine's topology: dropped");
                return;
            };
            // The mirror's guard is gone before `apply` checks the page.
            let cmds = view::command(&site, &state.engine.mirror(), page, viewer, &msg);
            match cmds {
                Ok(cmds) => match state
                    .apply(
                        page,
                        cmds,
                        Some(session),
                        &state.audit.ws_actor(session, viewer),
                    )
                    .await
                {
                    Ok(()) => {}
                    Err(crate::ChangeError::Refused(e)) => {
                        tracing::warn!(page = %page.id, error = %e, "WS command refused");
                    }
                    Err(crate::ChangeError::Engine(e)) => {
                        tracing::warn!(page = %page.id, error = %e, "WS command failed");
                    }
                },
                Err(e) => tracing::warn!(page = %page.id, error = %e, "WS command refused"),
            }
        }
    }
}

#[cfg(test)]
mod tests;
