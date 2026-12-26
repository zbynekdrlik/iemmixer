//! API client for server communication

use gloo_net::http::Request;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortController, RequestInit, Response};

use wstack_login::{Tried, page};

/// Base URL for API calls (same origin)
const API_BASE: &str = "/api";

/// Network timeout in milliseconds
const NETWORK_TIMEOUT_MS: i32 = 5000;

fn yes() -> bool {
    true
}

/// Member info from server
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub has_photo: bool,
    /// Plays in the band that plays (#58); a server that does not say:
    /// everyone plays.
    #[serde(default = "yes")]
    pub playing: bool,
}

/// Re-export Channel from iem_core to avoid duplicate type
pub use iem_core::Channel;

/// API error
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

impl ApiError {
    /// The error a refused answer carries: the server's `{code, message}`
    /// when its body is one, else `HTTP_<status>`.
    pub fn of(status: u16, body: &str) -> Self {
        serde_json::from_str(body).unwrap_or_else(|_| Self {
            code: format!("HTTP_{status}"),
            message: format!("Server error: {status}"),
        })
    }
}

/// A read of the band that gave none: the answer's status (0: none came, a
/// timeout) and the server's code (`HTTP_<status>` without one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineupError {
    pub status: u16,
    pub code: String,
}

impl LineupError {
    /// No answer (no network, a timeout).
    pub fn unanswered(code: &str) -> Self {
        Self {
            status: 0,
            code: code.to_string(),
        }
    }
}

/// `GET /api/lineup`'s answer (#58) by its status and body: the band that
/// plays and what the bearer may do, or `None` on a site without a roster
/// (204, or the 404 `NOT_CONFIGURED` of a server from before Part C).
pub fn lineup_answer(status: u16, body: &str) -> Result<Option<iem_core::LineupInfo>, LineupError> {
    match status {
        200 => serde_json::from_str(body)
            .map(Some)
            .map_err(|_| LineupError {
                status,
                code: "UNREADABLE".to_string(),
            }),
        204 => Ok(None),
        _ => {
            let code = ApiError::of(status, body).code;
            if status == 404 && code == "NOT_CONFIGURED" {
                Ok(None)
            } else {
                Err(LineupError { status, code })
            }
        }
    }
}

/// The URL that reads the band for the page `page` (#61 review I2: whether
/// THAT page's person plays, so the engineer on a person's page gets the
/// notice when that person does not). Anything but an id's characters is
/// percent-encoded (the page comes from the route, which anyone can type).
pub fn lineup_url(page: &str) -> String {
    use std::fmt::Write as _;
    let mut query = String::with_capacity(page.len());
    for b in page.bytes() {
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
            query.push(char::from(b));
        } else {
            let _ = write!(query, "%{b:02X}");
        }
    }
    format!("{API_BASE}/lineup?page={query}")
}

/// `GET /api/lineup?page=<page>` (#58): which band plays, whether the page
/// `page` plays in it, and what the signed-in person may do; `None` on a
/// site without a roster. A read that has not answered after
/// [`NETWORK_TIMEOUT_MS`] is aborted, an error (#61 review C2: a read that
/// hangs never leaves the page without a band).
pub async fn get_lineup(page: &str) -> Result<Option<iem_core::LineupInfo>, LineupError> {
    let controller =
        AbortController::new().map_err(|_| LineupError::unanswered("NO_ABORT_CONTROLLER"))?;
    let abort = controller.clone();
    let timeout = Closure::once_into_js(move || abort.abort());
    if let Some(window) = web_sys::window() {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            timeout.unchecked_ref(),
            NETWORK_TIMEOUT_MS,
        );
    }
    let resp = Request::get(&lineup_url(page))
        .abort_signal(Some(&controller.signal()))
        .send()
        .await
        .map_err(|_| LineupError::unanswered("NETWORK"))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    lineup_answer(status, &body)
}

/// Get list of band members
pub async fn get_members() -> Result<Vec<MemberInfo>, String> {
    let resp = Request::get(&format!("{}/members", API_BASE))
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    if resp.ok() {
        resp.json().await.map_err(|e| format!("Parse error: {}", e))
    } else {
        Err(format!("Server error: {}", resp.status()))
    }
}

/// Where the mixer is reachable (LAN URL, public host) — `GET /api/site`.
pub async fn get_site_links() -> Result<iem_core::tunnel::SiteLinks, String> {
    let resp = Request::get(&format!("{}/site", API_BASE))
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;
    if resp.ok() {
        resp.json().await.map_err(|e| format!("Parse error: {}", e))
    } else {
        Err(format!("Server error: {}", resp.status()))
    }
}

/// Get list of band members with timeout
/// Returns NETWORK_TIMEOUT error if fetch takes longer than timeout_ms
pub async fn get_members_with_timeout() -> Result<Vec<MemberInfo>, String> {
    let window = web_sys::window().ok_or("No window")?;

    // Create abort controller for timeout
    let controller = AbortController::new().map_err(|_| "Failed to create AbortController")?;
    let signal = controller.signal();

    // Set up timeout to abort the fetch
    let controller_clone = controller.clone();
    let timeout_closure = Closure::once_into_js(move || {
        controller_clone.abort();
    });

    window
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            timeout_closure.as_ref().unchecked_ref(),
            NETWORK_TIMEOUT_MS,
        )
        .map_err(|_| "Failed to set timeout")?;

    // Create fetch request with abort signal
    let opts = RequestInit::new();
    opts.set_method("GET");
    opts.set_signal(Some(&signal));

    let url = format!("{}/members", API_BASE);
    let request = web_sys::Request::new_with_str_and_init(&url, &opts)
        .map_err(|_| "Failed to create request")?;

    // Perform fetch
    let fetch_promise = window.fetch_with_request(&request);
    let result = JsFuture::from(fetch_promise).await;

    match result {
        Ok(resp) => {
            let response: Response = resp.dyn_into().map_err(|_| "Invalid response")?;
            if !response.ok() {
                return Err(format!("Server error: {}", response.status()));
            }

            let json_promise = response.json().map_err(|_| "Failed to get JSON")?;
            let json = JsFuture::from(json_promise)
                .await
                .map_err(|_| "Failed to parse JSON")?;

            let members: Vec<MemberInfo> =
                serde_wasm_bindgen::from_value(json).map_err(|e| format!("Parse error: {}", e))?;
            Ok(members)
        }
        Err(_) => {
            // Fetch was aborted (timeout) or network error
            Err("NETWORK_TIMEOUT".to_string())
        }
    }
}

/// Logs in with a PIN on `member`'s tile; the page remembers who is in.
pub async fn login(member: &str, pin: &str) -> Result<(), String> {
    let tried = page::enter(Some(member), pin).await;
    if tried == Tried::NoServer {
        // An older server is there again: the page loads anew.
        crate::auth::ask().await;
    }
    match login_error_message(&tried) {
        Some(why) => Err(why),
        None => {
            if let Tried::In(name) = tried {
                crate::auth::set(Some(name));
            }
            Ok(())
        }
    }
}

/// What the login page says of a try; nothing once somebody is in.
fn login_error_message(tried: &Tried) -> Option<String> {
    let why = match tried {
        Tried::In(_) => return None,
        Tried::Wrong => "Invalid PIN".into(),
        Tried::Nobody => "This person is no longer in the band".into(),
        Tried::NoPin => "No PIN is set yet. Ask the engineer".into(),
        Tried::Wait(seconds) => too_many(Some(*seconds)),
        Tried::NoServer => "The mixer does not answer. Try again".into(),
    };
    Some(why)
}

fn too_many(seconds: Option<u64>) -> String {
    let seconds = seconds.unwrap_or(1);
    format!("Too many attempts. Try again in {seconds} s")
}

/// Mute all channels for a member (batch operation)
pub async fn batch_mute_all(member: &str) -> Result<(), String> {
    let resp = Request::post(&format!("{}/mixer/{}/batch", API_BASE, member))
        .json(&serde_json::json!({ "operation": "mute_all" }))
        .map_err(|e| format!("Request error: {}", e))?
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    if resp.ok() {
        Ok(())
    } else {
        Err(format!("Server error: {}", resp.status()))
    }
}

/// What a band switch came to (#58).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switched {
    /// The band plays now (204).
    Now,
    /// The mixer dropped in the middle: the switch finishes once it is back
    /// (202 `SWITCH_PENDING`). Not a failure.
    Pending,
}

/// A switch that did not happen: the answer's status (0: no answer) and
/// the server's code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchFailure {
    pub status: u16,
    pub code: String,
}

/// `POST /api/lineup/switch`'s answer by its status and body.
pub fn switch_answer(status: u16, body: &str) -> Result<Switched, SwitchFailure> {
    match status {
        202 => Ok(Switched::Pending),
        200..=299 => Ok(Switched::Now),
        _ => Err(SwitchFailure {
            status,
            code: ApiError::of(status, body).code,
        }),
    }
}

/// `POST /api/lineup/switch` (#58): band `to` plays from now on.
pub async fn switch_lineup(to: &str) -> Result<Switched, SwitchFailure> {
    let no_answer = |code: &str| SwitchFailure {
        status: 0,
        code: code.to_string(),
    };
    let resp = Request::post(&format!("{API_BASE}/lineup/switch"))
        .json(&iem_core::SwitchRequest { to: to.to_string() })
        .map_err(|_| no_answer("REQUEST"))?
        .send()
        .await
        .map_err(|_| no_answer("NETWORK"))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    switch_answer(status, &body)
}

/// Change PIN for a member.
///
/// - `old_pin`: current PIN (required for regular members, empty for engineers)
/// - `new_pin`: the new 4-digit PIN
/// - `member`: target member ID (used by engineers, also sent by members for consistency)
pub async fn change_pin(old_pin: &str, new_pin: &str, member: &str) -> Result<(), String> {
    let _changing = crate::auth::Changing::start();

    #[derive(Serialize)]
    struct ChangePinRequest<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        old_pin: Option<&'a str>,
        new_pin: &'a str,
        member: &'a str,
    }

    let resp = Request::post(&format!("{}/auth/change-pin", API_BASE))
        .json(&ChangePinRequest {
            old_pin: if old_pin.is_empty() {
                None
            } else {
                Some(old_pin)
            },
            new_pin,
            member,
        })
        .map_err(|e| format!("Request error: {}", e))?
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    // A change of the page's own PIN ends every login made with the old one,
    // this page's too; the answer carries the cookie of a new one (#72).
    if resp.ok() {
        Ok(())
    } else {
        let wait = resp.headers().get("retry-after");
        Err(change_pin_error(resp.status(), wait.as_deref()))
    }
}

/// The PIN dialog's text for a refused change (`status` = HTTP status,
/// `wait` = the `Retry-After` header).
pub fn change_pin_error(status: u16, wait: Option<&str>) -> String {
    match status {
        400 => "PIN must be exactly 4 digits".to_string(),
        401 => "Wrong current PIN".to_string(),
        429 => too_many(wait.and_then(|v| v.trim().parse().ok())),
        other => format!("Server error: {other}"),
    }
}

/// Upload a member's profile photo (base64 JPEG)
pub async fn upload_photo(member_id: &str, base64_jpeg: &str) -> Result<(), String> {
    let url = format!("/api/members/{}/photo", member_id);
    let resp = Request::post(&url)
        .json(&serde_json::json!({ "photo": base64_jpeg }))
        .map_err(|e| format!("Request error: {e}"))?
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;
    if resp.ok() {
        Ok(())
    } else {
        Err(format!("Server error: {}", resp.status()))
    }
}

/// Delete a member's profile photo
pub async fn delete_photo(member_id: &str) -> Result<(), String> {
    let url = format!("/api/members/{}/photo", member_id);
    let resp = Request::delete(&url)
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;
    if resp.ok() {
        Ok(())
    } else {
        Err(format!("Server error: {}", resp.status()))
    }
}

// === Backup API (engineer-only) ===

/// List available backups
pub async fn list_backups() -> Result<Vec<iem_core::BackupInfo>, String> {
    let resp = Request::get("/api/backups")
        .send()
        .await
        .map_err(|e| format!("{e}"))?;
    if !resp.ok() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.json().await.map_err(|e| format!("{e}"))
}

/// Preview a backup restore
pub async fn preview_restore(filename: &str) -> Result<iem_core::RestorePreview, String> {
    let resp = Request::post(&format!("/api/backups/{}/preview", filename))
        .send()
        .await
        .map_err(|e| format!("{e}"))?;
    if !resp.ok() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.json().await.map_err(|e| format!("{e}"))
}

/// Apply a backup restore
pub async fn apply_restore(filename: &str) -> Result<iem_core::RestoreResult, String> {
    let resp = Request::post(&format!("/api/backups/{}/restore", filename))
        .send()
        .await
        .map_err(|e| format!("{e}"))?;
    if !resp.ok() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.json().await.map_err(|e| format!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_errors_are_readable() {
        let text = |tried: Tried| login_error_message(&tried).unwrap();
        assert_eq!(login_error_message(&Tried::In("member1".into())), None);
        assert_eq!(text(Tried::Wrong), "Invalid PIN");
        assert_eq!(text(Tried::Wait(7)), "Too many attempts. Try again in 7 s");
        assert!(text(Tried::Nobody).contains("no longer"));
        assert!(text(Tried::NoPin).contains("engineer"));
        assert!(text(Tried::NoServer).contains("does not answer"));
    }

    #[test]
    fn lineup_info_reads_and_a_missing_playing_means_playing() {
        let member: MemberInfo =
            serde_json::from_str(r#"{"id":"member1","name":"Member 1"}"#).unwrap();
        assert!(member.playing, "a server without rosters: everyone plays");
        assert!(!member.has_photo);
        let away: MemberInfo = serde_json::from_str(
            r#"{"id":"member10","name":"Member 10","has_photo":true,"playing":false}"#,
        )
        .unwrap();
        assert!(!away.playing && away.has_photo);
        let info: iem_core::LineupInfo = serde_json::from_str(concat!(
            r#"{"active":{"id":"main","name":"Main band"},"#,
            r#""lineups":[{"id":"main","name":"Main band"},{"id":"youth","name":"Youth band"}],"#,
            r#""playing":true,"leader":true,"can_switch":true}"#
        ))
        .unwrap();
        assert_eq!(info.active.id, "main");
        assert_eq!(info.lineups[1].name, "Youth band");
        assert!(info.playing && info.leader && info.can_switch);
    }

    #[test]
    fn the_lineup_answer_reads_the_band_or_no_roster() {
        let json = concat!(
            r#"{"active":{"id":"youth","name":"Youth band"},"#,
            r#""lineups":[{"id":"main","name":"Main band"},{"id":"youth","name":"Youth band"}],"#,
            r#""playing":false,"leader":false,"can_switch":true}"#
        );
        let info = lineup_answer(200, json).unwrap().unwrap();
        assert_eq!(info.active.name, "Youth band");
        assert_eq!(info.lineups.len(), 2);
        assert!(!info.playing && !info.leader && info.can_switch);
        // A site without a roster: 204, or a server from before Part C.
        assert_eq!(lineup_answer(204, ""), Ok(None));
        let legacy = r#"{"code":"NOT_CONFIGURED","message":"this site has no roster"}"#;
        assert_eq!(lineup_answer(404, legacy), Ok(None));
        // Anything else is no answer on the band: its status and code.
        let gone = r#"{"code":"UNAUTHORIZED","message":"gone"}"#;
        assert_eq!(
            lineup_answer(401, gone),
            Err(LineupError {
                status: 401,
                code: "UNAUTHORIZED".into()
            })
        );
        assert_eq!(
            lineup_answer(404, ""),
            Err(LineupError {
                status: 404,
                code: "HTTP_404".into()
            })
        );
        assert_eq!(
            lineup_answer(500, r#"{"code":"NOT_CONFIGURED","message":"x"}"#),
            Err(LineupError {
                status: 500,
                code: "NOT_CONFIGURED".into()
            })
        );
        assert_eq!(
            lineup_answer(502, "<html>"),
            Err(LineupError {
                status: 502,
                code: "HTTP_502".into()
            })
        );
        assert_eq!(
            lineup_answer(200, "{}"),
            Err(LineupError {
                status: 200,
                code: "UNREADABLE".into()
            })
        );
        assert_eq!(
            LineupError::unanswered("NETWORK"),
            LineupError {
                status: 0,
                code: "NETWORK".into()
            }
        );
    }

    /// #61 review I2: the page asks whether ITS person plays (the engineer
    /// on a person's page gets the notice when that person does not).
    #[test]
    fn the_band_is_read_for_the_page() {
        assert_eq!(lineup_url("member2"), "/api/lineup?page=member2");
        assert_eq!(lineup_url("engineer"), "/api/lineup?page=engineer");
        assert_eq!(lineup_url("team_a-1"), "/api/lineup?page=team_a-1");
        // A route somebody typed: anything but an id's characters is escaped.
        assert_eq!(
            lineup_url("a b&c=d/e?"),
            "/api/lineup?page=a%20b%26c%3Dd%2Fe%3F"
        );
    }

    #[test]
    fn a_switch_answer_is_done_pending_or_refused() {
        assert_eq!(switch_answer(204, ""), Ok(Switched::Now));
        // The mixer dropped mid-switch: it finishes later, no failure.
        let pending = r#"{"code":"SWITCH_PENDING","message":"the engine went away"}"#;
        assert_eq!(switch_answer(202, pending), Ok(Switched::Pending));
        let busy = r#"{"code":"BUSY","message":"a switch runs"}"#;
        assert_eq!(
            switch_answer(409, busy),
            Err(SwitchFailure {
                status: 409,
                code: "BUSY".into()
            })
        );
        assert_eq!(
            switch_answer(502, "Bad Gateway"),
            Err(SwitchFailure {
                status: 502,
                code: "HTTP_502".into()
            })
        );
        assert_eq!(switch_answer(199, "").unwrap_err().status, 199);
        assert_eq!(switch_answer(300, "").unwrap_err().status, 300);
    }

    #[test]
    fn pin_change_errors_are_readable() {
        assert_eq!(change_pin_error(400, None), "PIN must be exactly 4 digits");
        assert_eq!(change_pin_error(401, None), "Wrong current PIN");
        assert_eq!(change_pin_error(500, None), "Server error: 500");
        for (wait, seconds) in [(Some("7"), 7), (Some("soon"), 1), (None, 1)] {
            assert_eq!(
                change_pin_error(429, wait),
                format!("Too many attempts. Try again in {seconds} s")
            );
        }
    }
}
