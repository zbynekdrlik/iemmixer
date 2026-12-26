//! Who is in (#189). The PINs, the logins, the browser's cookie and the
//! guard against guessing are `wstack-login`'s; what a login may do is ours:
//!
//! - A member's page opens to that member and to the engineer. On a
//!   member's tile the member's own PIN counts first, then the engineer's
//!   ([`names_for`]), so a member who picked the engineer's PIN is a member
//!   (#72).
//! - A login counts only while its person exists ([`person_exists`]): the
//!   roster is asked at each request, and once a second for an open
//!   WebSocket ([`over`]).
//! - The box's own checks let themselves in with a pass
//!   (`iem_core::pass_key`), which counts by the same rules.
//!
//! Every handler that is not for everybody starts with [`viewer`],
//! [`page_viewer`] or [`engineer`]. A browser sends the cookie by itself, so
//! a `GET` handler must not change anything (`Door::who` tells a foreign
//! page only by what a browser says of a changing request or a WebSocket).

mod change_pin;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use axum::Json;
use axum::extract::ws::{CloseFrame, Message};
use axum::http::{HeaderMap, StatusCode, header};
use iem_core::{ApiError, Config};
use tokio::time::Instant;
use wstack_login::{Door, Event, LONGEST, Login, Origin, Refusal, What};

pub use change_pin::change_pin;
pub use iem_core::pass_key::COOKIE;

use crate::pin_store::ENGINEER_ID;
use crate::roster_state::RosterState;
use crate::view::Viewer;
use crate::{AppState, audit};

pub type Reject = (StatusCode, Json<ApiError>);

/// How often [`over`] looks.
const LOOK: Duration = Duration::from_secs(1);

/// How long a socket that was opened with a pass stays: a soak of two hours
/// (the longest line of `sudo-lines.txt`) outlives its pass, which ends two
/// hours after it was made, by what comes before and after its run.
const PASS_SOCKET: Duration = LONGEST.saturating_add(Duration::from_secs(600));

/// Whether `id` logs in and owns a PIN: legacy, a site member; roster mode
/// (#58), a person of the roster, whether they play in the band that plays
/// or not, or the site's engineer. A person the roster no longer holds is
/// nobody.
fn exists(roster: Option<&RosterState>, site: &Config, id: &str) -> bool {
    match roster {
        Some(r) => {
            r.roster.person(id).is_some() || (id == ENGINEER_ID && site.member(id).is_some())
        }
        None => site.member(id).is_some(),
    }
}

/// Whether `id` is somebody now ([`exists`]).
pub fn person_exists(state: &AppState, id: &str) -> bool {
    exists(state.roster().as_ref(), &state.site_config, id)
}

/// The names whose PIN counts on the tile `who`: the member's own first,
/// then the engineer's; the engineer's alone on their tile and without one;
/// nobody's on a tile that does not exist.
fn names_for(roster: Option<&RosterState>, site: &Config, who: Option<&str>) -> Vec<String> {
    match who {
        None | Some("" | ENGINEER_ID) => vec![ENGINEER_ID.into()],
        Some(who) if exists(roster, site, who) => vec![who.into(), ENGINEER_ID.into()],
        Some(_) => Vec::new(),
    }
}

/// The door of a server with these people, over `login`.
pub fn door(
    login: Arc<Login>,
    roster: Arc<RwLock<Option<RosterState>>>,
    site: Arc<Config>,
) -> Door {
    Door::new(login, COOKIE, move |who| {
        let roster = roster.read().unwrap_or_else(|e| e.into_inner());
        names_for(roster.as_ref(), &site, who)
    })
}

fn unauthorized() -> Reject {
    (StatusCode::UNAUTHORIZED, Json(ApiError::unauthorized()))
}

fn forbidden(why: &str) -> Reject {
    (StatusCode::FORBIDDEN, Json(ApiError::new("FORBIDDEN", why)))
}

/// `name` as a viewer, while they are somebody. The engineer always is.
fn known(state: &AppState, name: String) -> Option<Viewer> {
    let engineer = name == ENGINEER_ID;
    (engineer || person_exists(state, &name)).then_some(Viewer {
        sub: name,
        engineer,
    })
}

/// Whose request it is: 401 for nobody's, 403 for one that a foreign page
/// asks for, 503 for an old page's.
pub fn viewer(state: &AppState, headers: &HeaderMap) -> Result<Viewer, Reject> {
    match state.door.who(headers) {
        Ok(name) => known(state, name).ok_or_else(unauthorized),
        Err(StatusCode::FORBIDDEN) => Err(forbidden("asked for by the page of another server")),
        // For one release (goes with `old_pins`): only a page of before the
        // update sends this header. Told 401 it would go to its own login,
        // which no longer works; so it goes on to its socket, whose close
        // makes it load anew (`mixer_ws`).
        Err(_) if headers.contains_key(header::AUTHORIZATION) => Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiError::new(
                "OLD_PAGE",
                "This page is of before an update: load it again",
            )),
        )),
        Err(_) => Err(unauthorized()),
    }
}

/// [`viewer`], if the page `page` is theirs to open: their own, or any for
/// the engineer. 403 for another member.
pub fn page_viewer(state: &AppState, headers: &HeaderMap, page: &str) -> Result<Viewer, Reject> {
    let viewer = viewer(state, headers)?;
    if viewer.engineer || viewer.sub == page {
        Ok(viewer)
    } else {
        tracing::warn!(%page, sub = %viewer.sub, "denied: cross-member access");
        Err(forbidden("Access denied to this member's mixer"))
    }
}

/// [`viewer`], if it is the engineer. 403 for a member.
pub fn engineer(state: &AppState, headers: &HeaderMap) -> Result<Viewer, Reject> {
    let viewer = viewer(state, headers)?;
    if viewer.engineer {
        Ok(viewer)
    } else {
        Err(forbidden("Engineer only"))
    }
}

/// Whether nothing but a pass lets `headers` in. A login's value has no dot.
fn only_a_pass(state: &AppState, headers: &HeaderMap) -> bool {
    let mut by_pass = false;
    for cookie in headers.get_all(header::COOKIE) {
        for pair in cookie.to_str().unwrap_or_default().split(';') {
            let value = pair.split_once('=').map_or("", |(_, value)| value.trim());
            if state.login.who(value).is_some() {
                by_pass = value.starts_with("pass.");
                if !by_pass {
                    return false;
                }
            }
        }
    }
    by_pass
}

/// Waits until the login that opened a WebSocket as `viewer` is over: they
/// logged out, their PIN was changed or removed, or they are no person any
/// more. Whoever serves a WebSocket waits for this too, and closes it with
/// [`signed_out`]. A socket opened with a pass stays past the pass's end,
/// but no longer than [`PASS_SOCKET`].
pub async fn over(state: &AppState, headers: &HeaderMap, viewer: &Viewer) {
    let pass_until = Instant::now() + PASS_SOCKET;
    let by_pass = only_a_pass(state, headers);
    loop {
        // The same person: another login in the headers does not hold it.
        let is_in = match self::viewer(state, headers) {
            Ok(now) => now == *viewer,
            Err(_) => {
                let is_time = !pass_until.duration_since(Instant::now()).is_zero();
                by_pass && is_time && known(state, viewer.sub.clone()).is_some()
            }
        };
        if !is_in {
            return;
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// The close of a WebSocket whose login is [`over`]: the page asks who is in
/// and opens the login.
pub fn signed_out() -> Message {
    Message::Close(Some(CloseFrame {
        code: crate::mixer_ws::CLOSE_SIGNED_OUT,
        reason: "signed out".into(),
    }))
}

/// Refusals of each kind (wrong PINs, all others) written to the audit log
/// within [`REFUSALS_EVERY`]. Whoever reaches the page can have as many as
/// they like, and must not hide wrong PINs behind made-up names.
const REFUSALS_KEPT: u32 = 60;
const REFUSALS_EVERY: Duration = Duration::from_secs(3600);

/// The refused logins since the server started.
#[derive(Debug, Default)]
pub struct Refusals {
    /// Wrong PINs, straight and through the tunnel (the engineer's console).
    pub lan: AtomicU64,
    pub tunnel: AtomicU64,
    wrong: Hour,
    others: Hour,
}

/// Since when this hour's refusals are counted, and how many there were.
#[derive(Debug, Default)]
struct Hour(Mutex<Option<(Instant, u32)>>);

impl Refusals {
    /// One more wrong PIN.
    fn count(&self, origin: Origin) {
        let count = match origin {
            Origin::Direct => &self.lan,
            Origin::Tunnel => &self.tunnel,
        };
        count.fetch_add(1, Ordering::Relaxed);
    }
}

impl Hour {
    /// Whether one more now is still to be written down.
    fn is_kept(&self, now: Instant) -> bool {
        let mut hour = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (since, count) = hour
            .filter(|(since, _)| now.duration_since(*since) < REFUSALS_EVERY)
            .unwrap_or((now, 0));
        *hour = Some((since, count.saturating_add(1)));
        if count == REFUSALS_KEPT {
            tracing::warn!(
                kept = REFUSALS_KEPT,
                "many refused logins: the audit log keeps no more of them this hour"
            );
        }
        count < REFUSALS_KEPT
    }
}

/// Writes down what the door did (#153): every login and logout, and the
/// refusals up to [`REFUSALS_KEPT`] an hour. What was typed as an unknown
/// name is not written: it may be a PIN.
pub fn told(state: &AppState, event: &Event<'_>) {
    let origin = match event.origin {
        Origin::Direct => "lan",
        Origin::Tunnel => "tunnel",
    };
    let device = {
        // The network's own address never changes after the start.
        let config = state.config.try_read();
        let own = config.ok().and_then(|c| c.local_public_ip.clone());
        audit::Device::of(Some((event.address, origin)), event.headers, &own)
    };
    let (sub, person, control, new) = match event.what {
        What::In { name, who } => {
            let tile = serde_json::Value::from(who.unwrap_or_default());
            (name, Some(name), "login", tile)
        }
        What::Out(name) => (name, Some(name), "logout", serde_json::Value::Null),
        What::Refused { who, why } => {
            if *why == Refusal::Wrong {
                state.refusals.count(event.origin);
            }
            let why = match why {
                Refusal::Wrong => "wrong-pin",
                Refusal::NoPin => "no-pin",
                Refusal::Wait(_) => "wait",
                Refusal::Fault => "fault",
            };
            // An existing person's id, or the engineer's tile.
            let who = who.filter(|who| !who.is_empty()).unwrap_or(ENGINEER_ID);
            ("", Some(who), "login-refused", why.into())
        }
        What::Unknown { .. } => ("", None, "login-refused", "unknown-person".into()),
    };
    tracing::info!(
        sub,
        person,
        value = %new,
        addr = device.addr.as_deref().unwrap_or("-"),
        origin,
        agent = device.agent.as_deref().unwrap_or("-"),
        device = device.id.as_deref().unwrap_or("-"),
        "{control}"
    );
    let hour = match event.what {
        What::Refused {
            why: Refusal::Wrong,
            ..
        } => Some(&state.refusals.wrong),
        What::Refused { .. } | What::Unknown { .. } => Some(&state.refusals.others),
        What::In { .. } | What::Out(_) => None,
    };
    if hour.is_some_and(|hour| !hour.is_kept(Instant::now())) {
        return;
    }
    let actor = audit::Actor {
        sub: sub.to_string(),
        engineer: sub == ENGINEER_ID,
        via: audit::Via::Login,
        ctx: state.next_session(),
        session: None,
        device,
    };
    // The engineer is no member: their entries name no person, as before.
    let person = person.filter(|p| *p != ENGINEER_ID).map(str::to_string);
    state.audit_event(&actor, person, control, serde_json::Value::Null, new);
}

#[cfg(test)]
pub(crate) mod tests;
