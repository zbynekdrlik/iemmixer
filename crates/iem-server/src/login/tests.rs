//! Who is let in, to what, and until when: over the server's own routes, its
//! sockets included.

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::Request;
use axum::response::Response;
use serde_json::{Value, json};
use tower::util::ServiceExt;

use super::*;
use crate::audit::{AuditQuery, Entry};
use crate::roster_state::tests::test_roster;
use crate::routes::api_tests::{app, pass, router};

const ENGINEER_PIN: &str = "2468";
const MEMBER_PIN: &str = "1357";
const WRONG_PIN: &str = "9753";
const NEW_PIN: &str = "8642";
const LOOPBACK: [u8; 4] = [127, 0, 0, 1];

/// The test site where member1 and the engineer have a PIN and member2 has
/// none, as a client on the LAN sees it.
fn site() -> (tempfile::TempDir, AppState, Router) {
    let dir = tempfile::tempdir().unwrap();
    let (state, api) = app(dir.path());
    state.pin_store.set(ENGINEER_ID, ENGINEER_PIN).unwrap();
    state.pin_store.set("member1", MEMBER_PIN).unwrap();
    (dir, state, api)
}

/// The API as a client at `peer` sees it.
fn from(state: &AppState, peer: [u8; 4]) -> Router {
    crate::routes::api_routes(state.clone())
        .with_state(state.clone())
        .layer(MockConnectInfo(SocketAddr::from((peer, 40000))))
}

async fn send(
    api: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Response {
    let mut req = Request::builder().method(method).uri(uri);
    if body.is_some() {
        req = req.header("content-type", "application/json");
    }
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let body = Body::from(body.map(|b| b.to_string()).unwrap_or_default());
    api.clone().oneshot(req.body(body).unwrap()).await.unwrap()
}

async fn enter(api: &Router, who: &str, pin: &str, headers: &[(&str, &str)]) -> Response {
    let body = json!({"who": who, "pin": pin});
    send(api, "POST", "/api/login", headers, Some(body)).await
}

async fn json_of(resp: Response) -> Value {
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 16)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// The `Cookie` header with which the browser comes back.
fn cookie_of(resp: &Response) -> String {
    let set = resp.headers()[header::SET_COOKIE].to_str().unwrap();
    set.split(';').next().unwrap().to_string()
}

/// Logs in; the browser's `Cookie` header.
async fn logged_in(api: &Router, who: &str, pin: &str) -> String {
    let resp = enter(api, who, pin, &[]).await;
    assert_eq!(resp.status(), StatusCode::OK, "{who}");
    cookie_of(&resp)
}

pub(crate) fn pass_cookie(sub: &str) -> String {
    format!("{COOKIE}={}", pass(sub))
}

async fn get(api: &Router, uri: &str, cookie: &str) -> StatusCode {
    send(api, "GET", uri, &[("cookie", cookie)], None)
        .await
        .status()
}

/// Whose session the server says `cookie` is.
async fn session(api: &Router, cookie: &str) -> Value {
    json_of(send(api, "GET", "/api/session", &[("cookie", cookie)], None).await).await
}

async fn change(api: &Router, cookie: &str, body: Value) -> Response {
    let headers = [("cookie", cookie)];
    send(api, "POST", "/api/auth/change-pin", &headers, Some(body)).await
}

/// The test roster with `active` playing, minus the people in `gone` (who
/// left: removed).
fn roster_without(active: &str, gone: &[&str]) -> RosterState {
    let mut r = test_roster(active);
    let roster = Arc::make_mut(&mut r.roster);
    roster.people.retain(|p| !gone.contains(&p.id.as_str()));
    for l in &mut roster.lineups {
        l.sets.retain(|_, p| !gone.contains(&p.as_str()));
        l.leaders.retain(|p| !gone.contains(&p.as_str()));
    }
    r
}

// ---- Logging in ----

/// One PIN on one tile: the member's own opens their page and nobody
/// else's, the engineer's every page, whatever tile it was typed on.
#[tokio::test]
async fn a_members_page_opens_to_the_member_and_to_the_engineer() {
    let (_dir, _state, api) = site();
    let own = enter(&api, "member1", MEMBER_PIN, &[]).await;
    let member = cookie_of(&own);
    assert_eq!(json_of(own).await, "member1");
    assert_eq!(session(&api, &member).await, "member1");
    assert_eq!(
        get(&api, "/api/mixer/member1", &member).await,
        StatusCode::OK
    );
    for page in ["member2", "engineer", "translator"] {
        let uri = format!("/api/mixer/{page}");
        assert_eq!(
            get(&api, &uri, &member).await,
            StatusCode::FORBIDDEN,
            "{page}"
        );
    }
    for tile in ["member1", "member2", "engineer", ""] {
        let engineer = logged_in(&api, tile, ENGINEER_PIN).await;
        assert_eq!(session(&api, &engineer).await, "engineer", "{tile}");
        for page in ["member1", "member2", "engineer"] {
            let uri = format!("/api/mixer/{page}");
            assert_eq!(get(&api, &uri, &engineer).await, StatusCode::OK, "{page}");
        }
    }
}

/// #72: a member who picked the engineer's PIN stays a member on their tile.
#[tokio::test]
async fn a_member_with_the_engineers_pin_is_a_member() {
    let (_dir, state, api) = site();
    state.pin_store.set("member2", ENGINEER_PIN).unwrap();
    let own = logged_in(&api, "member2", ENGINEER_PIN).await;
    assert_eq!(session(&api, &own).await, "member2");
    let other = logged_in(&api, "member1", ENGINEER_PIN).await;
    assert_eq!(session(&api, &other).await, "engineer");
}

#[tokio::test]
async fn who_is_not_let_in_gets_no_cookie() {
    let (_dir, _state, api) = site();
    for (tile, pin, want) in [
        ("member1", WRONG_PIN, StatusCode::UNAUTHORIZED),
        ("member1", "", StatusCode::UNAUTHORIZED),
        ("engineer", MEMBER_PIN, StatusCode::UNAUTHORIZED),
        ("member2", MEMBER_PIN, StatusCode::UNAUTHORIZED),
        ("nobody", ENGINEER_PIN, StatusCode::NOT_FOUND),
    ] {
        let resp = enter(&api, tile, pin, &[]).await;
        assert_eq!(resp.status(), want, "{tile}");
        assert!(resp.headers().get(header::SET_COOKIE).is_none(), "{tile}");
    }
    assert_eq!(session(&api, "").await, Value::Null);
    let uri = "/api/mixer/member1";
    assert_eq!(get(&api, uri, "").await, StatusCode::UNAUTHORIZED);
    let made_up = format!("{COOKIE}=0123456789abcdef");
    assert_eq!(get(&api, uri, &made_up).await, StatusCode::UNAUTHORIZED);
}

/// The page's script never sees the login, another site's page never sends
/// it, and over HTTPS it goes over nothing else.
#[tokio::test]
async fn the_cookie_is_out_of_reach() {
    let (_dir, _state, api) = site();
    let set = |resp: Response| {
        let set = resp.headers()[header::SET_COOKIE].to_str().unwrap();
        set.to_string()
    };
    let plain = set(enter(&api, "member1", MEMBER_PIN, &[]).await);
    assert!(plain.starts_with("iemmixer="), "{plain}");
    let https = [
        ("origin", "https://mixer.example.org"),
        ("host", "mixer.example.org"),
    ];
    let secure = set(enter(&api, "member1", MEMBER_PIN, &https).await);
    assert!(secure.starts_with("__Host-iemmixer="), "{secure}");
    assert!(secure.contains("; Secure"), "{secure}");
    for cookie in [plain, secure] {
        for part in ["; HttpOnly", "; SameSite=Strict"] {
            assert!(cookie.contains(part), "{cookie}");
        }
    }
}

#[tokio::test]
async fn the_fourth_try_after_three_mistakes_waits_even_with_the_right_pin() {
    let (_dir, state, api) = site();
    for _ in 0..3 {
        let resp = enter(&api, "member1", WRONG_PIN, &[]).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }
    let resp = enter(&api, "member1", MEMBER_PIN, &[]).await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let after = resp.headers()[header::RETRY_AFTER].to_str().unwrap();
    assert!((1..=60).contains(&after.parse::<u64>().unwrap()), "{after}");
    // Another device does not wait.
    let other = from(&state, [10, 0, 0, 51]);
    logged_in(&other, "member1", MEMBER_PIN).await;
}

/// The tunnel's word for the client counts only from this host: another one
/// neither escapes its wait with it nor makes others wait.
#[tokio::test]
async fn a_forged_client_address_changes_nothing() {
    let (_dir, state, api) = site();
    for n in 0..4 {
        let ip = format!("203.0.113.{n}");
        let forged = [("cf-connecting-ip", ip.as_str())];
        let pin = if n < 3 { WRONG_PIN } else { MEMBER_PIN };
        let status = enter(&api, "member1", pin, &forged).await.status();
        let want = if n < 3 {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::TOO_MANY_REQUESTS
        };
        assert_eq!(status, want, "try {n}");
    }
    let tunnel = from(&state, LOOPBACK);
    for n in 0..4 {
        let ip = format!("203.0.113.{n}");
        let client = [("cf-connecting-ip", ip.as_str())];
        let resp = enter(&tunnel, "member1", MEMBER_PIN, &client).await;
        assert_eq!(resp.status(), StatusCode::OK, "client {n}");
    }
    assert_eq!(state.refusals.lan.load(Ordering::Relaxed), 3);
    assert_eq!(state.refusals.tunnel.load(Ordering::Relaxed), 0);
    let client = [("cf-connecting-ip", "203.0.113.9")];
    enter(&tunnel, "member1", WRONG_PIN, &client).await;
    assert_eq!(state.refusals.tunnel.load(Ordering::Relaxed), 1);
}

// ---- Two people, one device ----

/// The second login takes the place of the first in the browser; a logout
/// ends the login on the server, not only in the browser.
#[tokio::test]
async fn one_device_has_one_login_and_a_logout_ends_it() {
    let (_dir, _state, api) = site();
    let first = logged_in(&api, "member1", MEMBER_PIN).await;
    let headers = [("cookie", first.as_str())];
    let resp = enter(&api, "engineer", ENGINEER_PIN, &headers).await;
    let second = cookie_of(&resp);
    assert_eq!(session(&api, &second).await, "engineer");
    assert!(
        second.starts_with("iemmixer=") && second != first,
        "in its place"
    );
    let elsewhere = logged_in(&api, "engineer", ENGINEER_PIN).await;
    let headers = [("cookie", second.as_str())];
    let out = send(&api, "POST", "/api/logout", &headers, None).await;
    assert_eq!(out.status(), StatusCode::NO_CONTENT);
    assert_eq!(session(&api, &second).await, Value::Null);
    let uri = "/api/mixer/member1";
    assert_eq!(get(&api, uri, &second).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        session(&api, &elsewhere).await,
        "engineer",
        "another device"
    );
}

// ---- Another site's page ----

/// The cookie comes by itself, so a page of another origin on the same site
/// could ask for a change with it: refused, at every kind of handler.
#[tokio::test]
async fn the_page_of_another_server_changes_nothing() {
    let (_dir, state, api) = site();
    let engineer = logged_in(&api, "engineer", ENGINEER_PIN).await;
    let foreign = [
        ("cookie", engineer.as_str()),
        ("host", "mixer.example.org"),
        ("origin", "http://other.example.org"),
    ];
    let new_pin = json!({"member": "member2", "new_pin": NEW_PIN});
    let event = json!([{"age_ms": 0, "page": "/", "control": "mute", "kind": "click"}]);
    for (uri, body) in [
        ("/api/auth/change-pin", Some(new_pin.clone())),
        ("/api/backups/capture", None),
        ("/api/ui-usage", Some(event)),
        (
            "/api/push/subscribe",
            Some(json!({"endpoint": "https://push.example.org"})),
        ),
        ("/api/logout", None),
    ] {
        let resp = send(&api, "POST", uri, &foreign, body).await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{uri}");
    }
    assert!(!state.pin_store.has("member2").unwrap());
    assert_eq!(session(&api, &engineer).await, "engineer");
    let own = [
        ("cookie", engineer.as_str()),
        ("host", "mixer.example.org"),
        ("origin", "http://mixer.example.org"),
    ];
    let resp = send(&api, "POST", "/api/auth/change-pin", &own, Some(new_pin)).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

// ---- The roster ----

/// #58: a person of the roster logs in whether or not they play in the band
/// that plays (their page then says which one does).
#[tokio::test]
async fn a_person_who_does_not_play_logs_in() {
    let (_dir, state, api) = site();
    state.set_roster(Some(roster_without("youth", &[])));
    logged_in(&api, "member1", MEMBER_PIN).await;
    // member10 is a person without a PIN: a wrong one, not an unknown name.
    let resp = enter(&api, "member10", MEMBER_PIN, &[]).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let resp = enter(&api, "nobody", MEMBER_PIN, &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    // The engineer's tile is the site's.
    logged_in(&api, "engineer", ENGINEER_PIN).await;
}

/// #58: who is taken off the roster is out at once, with a PIN and a login
/// still stored, and with a pass; nobody sets a PIN for them.
#[tokio::test]
async fn a_removed_person_is_out_at_once() {
    let (_dir, state, api) = site();
    state.set_roster(Some(roster_without("main", &[])));
    let login = logged_in(&api, "member1", MEMBER_PIN).await;
    let uri = "/api/mixer/member1";
    assert_eq!(get(&api, uri, &login).await, StatusCode::OK);
    assert_eq!(
        get(&api, uri, &pass_cookie("member1")).await,
        StatusCode::OK
    );
    state.set_roster(Some(roster_without("main", &["member1"])));
    let own = json!({"old_pin": MEMBER_PIN, "new_pin": NEW_PIN});
    for cookie in [login, pass_cookie("member1")] {
        assert_eq!(get(&api, uri, &cookie).await, StatusCode::UNAUTHORIZED);
        let resp = change(&api, &cookie, own.clone()).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }
    for pin in [MEMBER_PIN, ENGINEER_PIN] {
        let resp = enter(&api, "member1", pin, &[]).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }
    let theirs = json!({"member": "member1", "new_pin": NEW_PIN});
    let resp = change(&api, &pass_cookie("engineer"), theirs).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    // The others still log in.
    logged_in(&api, "member2", ENGINEER_PIN).await;
}

// ---- Passes ----

/// A pass is its person's: the box's checks see what that person sees.
#[tokio::test]
async fn a_pass_lets_its_person_in_and_nobody_else() {
    let (_dir, _state, api) = site();
    let member = pass_cookie("member1");
    assert_eq!(session(&api, &member).await, "member1");
    assert_eq!(
        get(&api, "/api/mixer/member1", &member).await,
        StatusCode::OK
    );
    let other = get(&api, "/api/mixer/member2", &member).await;
    assert_eq!(other, StatusCode::FORBIDDEN);
    assert_eq!(
        get(&api, "/api/audit", &member).await,
        StatusCode::FORBIDDEN
    );
    let engineer = pass_cookie("engineer");
    assert_eq!(get(&api, "/api/audit", &engineer).await, StatusCode::OK);
    let nobody = pass_cookie("nobody");
    let resp = get(&api, "/api/mixer/nobody", &nobody).await;
    assert_eq!(resp, StatusCode::UNAUTHORIZED);
    let key = iem_core::pass_key::pass_key("another-synthetic-secret").unwrap();
    let forged = wstack_login::pass(&key, "engineer", Duration::from_secs(60));
    let forged = format!("{COOKIE}={forged}");
    assert_eq!(
        get(&api, "/api/audit", &forged).await,
        StatusCode::UNAUTHORIZED
    );
}

/// A state without a secret (a default config's) takes no pass at all.
#[tokio::test]
async fn without_a_secret_no_pass_counts() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new(crate::site_view::tests::test_config(), dir.path());
    let api = router(state);
    let engineer = pass_cookie("engineer");
    assert_eq!(
        get(&api, "/api/audit", &engineer).await,
        StatusCode::UNAUTHORIZED
    );
}

// ---- Changing a PIN ----

/// A member's change ends their logins on every device and lets this one in
/// anew; the engineer's stay.
#[tokio::test]
async fn a_members_change_ends_their_other_logins() {
    let (_dir, state, api) = site();
    let phone = logged_in(&api, "member1", MEMBER_PIN).await;
    let tablet = logged_in(&api, "member1", MEMBER_PIN).await;
    let engineer = logged_in(&api, "engineer", ENGINEER_PIN).await;
    let own = json!({"old_pin": MEMBER_PIN, "new_pin": NEW_PIN});
    let resp = change(&api, &phone, own).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let anew = cookie_of(&resp);
    assert_eq!(session(&api, &anew).await, "member1");
    for old in [phone, tablet] {
        assert_eq!(session(&api, &old).await, Value::Null);
    }
    assert_eq!(session(&api, &engineer).await, "engineer");
    assert!(state.pin_store.is_of("member1", NEW_PIN));
    let old = enter(&api, "member1", MEMBER_PIN, &[]).await;
    assert_eq!(old.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_wrong_current_pin_changes_nothing_and_counts() {
    let (_dir, state, api) = site();
    let phone = logged_in(&api, "member1", MEMBER_PIN).await;
    let wrong = json!({"old_pin": WRONG_PIN, "new_pin": NEW_PIN});
    for _ in 0..3 {
        let resp = change(&api, &phone, wrong.clone()).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(json_of(resp).await["code"], "INVALID_PIN");
    }
    let right = json!({"old_pin": MEMBER_PIN, "new_pin": NEW_PIN});
    let resp = change(&api, &phone, right).await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(resp.headers().get(header::RETRY_AFTER).is_some());
    assert_eq!(json_of(resp).await["code"], "TOO_MANY_ATTEMPTS");
    assert!(state.pin_store.is_of("member1", MEMBER_PIN));
    // The engineer's console counts the wrong ones, not the wait.
    assert_eq!(state.refusals.lan.load(Ordering::Relaxed), 3);
    assert_eq!(session(&api, &phone).await, "member1");
}

/// A member's request names nobody: `member` is not read from them.
#[tokio::test]
async fn a_member_changes_only_their_own_pin() {
    let (_dir, state, api) = site();
    let phone = logged_in(&api, "member1", MEMBER_PIN).await;
    for whose in ["engineer", "member2"] {
        let body = json!({"member": whose, "new_pin": NEW_PIN});
        let resp = change(&api, &phone, body).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{whose}");
        assert_eq!(json_of(resp).await["code"], "MISSING_OLD_PIN");
    }
    let body = json!({"member": "engineer", "old_pin": MEMBER_PIN, "new_pin": NEW_PIN});
    assert_eq!(change(&api, &phone, body).await.status(), StatusCode::OK);
    assert!(state.pin_store.is_of("member1", NEW_PIN));
    assert!(state.pin_store.is_of(ENGINEER_ID, ENGINEER_PIN));
}

/// The engineer sets anybody's PIN without the old one: it ends that
/// person's logins and nobody else's.
#[tokio::test]
async fn the_engineer_sets_any_pin() {
    let (_dir, state, api) = site();
    let member = logged_in(&api, "member1", MEMBER_PIN).await;
    let desk = logged_in(&api, "engineer", ENGINEER_PIN).await;
    let phone = logged_in(&api, "engineer", ENGINEER_PIN).await;
    let resp = change(
        &api,
        &desk,
        json!({"member": "member1", "new_pin": NEW_PIN}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(session(&api, &member).await, Value::Null);
    logged_in(&api, "member1", NEW_PIN).await;
    // Their own: this device stays in, the other is out.
    let resp = change(
        &api,
        &desk,
        json!({"member": "engineer", "new_pin": "9999"}),
    )
    .await;
    let anew = cookie_of(&resp);
    assert_eq!(session(&api, &anew).await, "engineer");
    assert_eq!(session(&api, &phone).await, Value::Null);
    assert!(state.pin_store.is_of(ENGINEER_ID, "9999"));
}

#[tokio::test]
async fn a_change_that_makes_no_sense_is_refused() {
    let (_dir, state, api) = site();
    let engineer = logged_in(&api, "engineer", ENGINEER_PIN).await;
    for (cookie, body, want, code) in [
        (
            "",
            json!({"new_pin": NEW_PIN}),
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
        ),
        (
            &*engineer,
            json!({"new_pin": NEW_PIN}),
            StatusCode::BAD_REQUEST,
            "MISSING_MEMBER",
        ),
        (
            &*engineer,
            json!({"member": "nobody", "new_pin": NEW_PIN}),
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
        ),
        (
            &*engineer,
            json!({"member": "member1", "new_pin": "12345"}),
            StatusCode::BAD_REQUEST,
            "INVALID_FORMAT",
        ),
        (
            &*engineer,
            json!({"member": "member1", "new_pin": "12a4"}),
            StatusCode::BAD_REQUEST,
            "INVALID_FORMAT",
        ),
    ] {
        let resp = change(&api, cookie, body.clone()).await;
        assert_eq!(resp.status(), want, "{body}");
        assert_eq!(json_of(resp).await["code"], code, "{body}");
    }
    assert!(state.pin_store.is_of("member1", MEMBER_PIN));
}

// ---- The audit log ----

async fn written(state: &AppState) -> Vec<Entry> {
    state.audit_flush().await;
    let mut all = state.audit.store.query(&AuditQuery::default()).unwrap();
    all.sort_by_key(|e| e.ts_ms);
    all
}

/// #153: who came, who left and who was refused, each with the device. What
/// was typed as an unknown name may be a PIN: it is written nowhere.
#[tokio::test]
async fn logins_refusals_and_logouts_are_written_down() {
    let (_dir, state, _) = site();
    let api = from(&state, LOOPBACK);
    let device = "0123456789abcdef0123456789abcdef";
    let id = format!("iemdev={device}");
    let headers = [
        ("user-agent", "phone"),
        ("cookie", id.as_str()),
        ("cf-connecting-ip", "203.0.113.7"),
    ];
    let mut all = Vec::new();
    let step = async |tile: &str, pin: &str| {
        let resp = enter(&api, tile, pin, &headers).await;
        // Entries of one millisecond have no order of their own.
        tokio::time::sleep(Duration::from_millis(2)).await;
        resp
    };
    let resp = step("member1", MEMBER_PIN).await;
    step("member2", ENGINEER_PIN).await;
    step("member1", WRONG_PIN).await;
    step("member2", WRONG_PIN).await;
    step("engineer", WRONG_PIN).await;
    step("4711", WRONG_PIN).await;
    let member = format!("{id}; {}", cookie_of(&resp));
    let mut leaving = headers;
    leaving[1].1 = &member;
    send(&api, "POST", "/api/logout", &leaving, None).await;
    for e in written(&state).await {
        assert_eq!(e.via, crate::audit::Via::Login);
        assert_eq!(e.device.id.as_deref(), Some(device));
        assert_eq!(e.device.agent.as_deref(), Some("phone"));
        assert_eq!(e.device.origin.as_deref(), Some("tunnel"));
        assert_eq!(e.device.addr.as_deref(), Some("203.0.113.7"));
        assert!(!serde_json::to_string(&e).unwrap().contains("4711"));
        all.push((e.control, e.sub, e.engineer, e.person, e.new));
    }
    let entry = |control: &str, sub: &str, person: Option<&str>, new: Value| {
        let (control, person) = (control.to_string(), person.map(str::to_string));
        (control, sub.to_string(), sub == "engineer", person, new)
    };
    assert_eq!(
        all,
        [
            entry("login", "member1", Some("member1"), json!("member1")),
            entry("login", "engineer", None, json!("member2")),
            entry("login-refused", "", Some("member1"), json!("wrong-pin")),
            entry("login-refused", "", Some("member2"), json!("wrong-pin")),
            entry("login-refused", "", None, json!("wrong-pin")),
            entry("login-refused", "", None, json!("unknown-person")),
            entry("logout", "member1", Some("member1"), Value::Null),
        ]
    );
}

/// Whoever reaches the page can have as many refusals as they like, so the
/// log keeps so many of them an hour; logins are always written.
#[tokio::test]
async fn a_flood_of_refusals_does_not_fill_the_log() {
    let (_dir, state, api) = site();
    for _ in 0..REFUSALS_KEPT + 5 {
        enter(&api, "nobody", WRONG_PIN, &[]).await;
    }
    enter(&api, "member2", WRONG_PIN, &[]).await;
    logged_in(&api, "member1", MEMBER_PIN).await;
    let all = written(&state).await;
    let count = |control: &str| all.iter().filter(|e| e.control == control).count();
    // The wrong PIN among them is there: made-up names do not hide it.
    assert_eq!(count("login-refused"), REFUSALS_KEPT as usize + 1);
    assert!(all.iter().any(|e| e.new == json!("wrong-pin")));
    assert_eq!(count("login"), 1);
    let hour = Hour::default();
    let start = Instant::now();
    assert!((0..REFUSALS_KEPT).all(|_| hour.is_kept(start)));
    assert!(!hour.is_kept(start + REFUSALS_EVERY - Duration::from_millis(1)));
    assert!(hour.is_kept(start + REFUSALS_EVERY), "a new hour");
}

// ---- Open sockets ----

pub(crate) type Socket = tungstenite::WebSocket<Wire>;

/// A connection that still reads what came once the other end has closed it,
/// as a browser's does: tungstenite answers an earlier ping first, and that
/// answer finds nobody there.
pub(crate) struct Wire(std::net::TcpStream);

impl std::io::Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl std::io::Write for Wire {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use std::io::ErrorKind::{BrokenPipe, ConnectionReset};
        match self.0.write(buf) {
            Err(e) if matches!(e.kind(), BrokenPipe | ConnectionReset) => Ok(buf.len()),
            written => written,
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// The API on a port of its own.
pub(crate) async fn served(state: &AppState) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let api = crate::routes::api_routes(state.clone()).with_state(state.clone());
    tokio::spawn(async move {
        let api = api.into_make_service_with_connect_info::<SocketAddr>();
        axum::serve(listener, api).await.unwrap();
    });
    port
}

/// Opens `path` with `headers`; the status when the server refuses.
pub(crate) async fn open(port: u16, path: &str, headers: &[(&str, &str)]) -> Result<Socket, u16> {
    use tungstenite::client::IntoClientRequest;
    use tungstenite::handshake::HandshakeError;
    use tungstenite::http::{HeaderName, HeaderValue};
    let mut request = format!("ws://127.0.0.1:{port}{path}")
        .into_client_request()
        .unwrap();
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes()).unwrap();
        let value = HeaderValue::from_str(value).unwrap();
        request.headers_mut().insert(name, value);
    }
    let opened = tokio::task::spawn_blocking(move || {
        let stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        match tungstenite::client(request, Wire(stream)) {
            Ok((socket, _)) => Ok(socket),
            Err(HandshakeError::Failure(tungstenite::Error::Http(resp))) => {
                Err(resp.status().as_u16())
            }
            Err(e) => panic!("{e}"),
        }
    });
    opened.await.unwrap()
}

/// The code with which the server closes `socket`, within ten seconds.
async fn close_code(mut socket: Socket) -> u16 {
    tokio::task::spawn_blocking(move || {
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            if let tungstenite::Message::Close(frame) = socket.read().unwrap() {
                return u16::from(frame.unwrap().code);
            }
        }
        panic!("the socket stays open");
    })
    .await
    .unwrap()
}

/// Whether the server still talks on `socket` after two looks of [`over`].
async fn stays(mut socket: Socket) -> Option<Socket> {
    tokio::time::sleep(2 * LOOK + Duration::from_millis(500)).await;
    tokio::task::spawn_blocking(move || {
        // Answers a ping, and has sent no close before it.
        let ping = tungstenite::Message::Ping(vec![7].into());
        socket.send(ping).ok()?;
        loop {
            match socket.read().ok()? {
                tungstenite::Message::Pong(_) => return Some(socket),
                tungstenite::Message::Close(_) => return None,
                _ => {}
            }
        }
    })
    .await
    .unwrap()
}

/// The sockets of the engineer's: a mixer page and, in a build with
/// `audio`, listen and talkback.
async fn sockets(state: &AppState, port: u16, cookie: &str) -> Vec<Socket> {
    let headers = [("cookie", cookie)];
    let id = "ab".repeat(8);
    let now = std::time::Instant::now();
    let talk = state
        .talk
        .lock()
        .unwrap()
        .acquire(1, "engineer", id.clone(), now)
        .is_ok();
    assert!(talk);
    let talkback = format!("/ws/talkback?talk={id}");
    let mut all = Vec::new();
    for path in ["/ws/member2?proto=3", &talkback, "/ws/audio"] {
        if path.contains("proto=") || cfg!(feature = "audio") {
            all.push(open(port, path, &headers).await.unwrap());
        }
    }
    all
}

#[tokio::test]
async fn a_logout_closes_every_socket_of_the_login() {
    let (_dir, state, api) = site();
    let port = served(&state).await;
    let engineer = logged_in(&api, "engineer", ENGINEER_PIN).await;
    let other = logged_in(&api, "engineer", ENGINEER_PIN).await;
    let all = sockets(&state, port, &engineer).await;
    let headers = [("cookie", other.as_str())];
    let elsewhere = open(port, "/ws/member2?proto=3", &headers).await.unwrap();
    let headers = [("cookie", engineer.as_str())];
    send(&api, "POST", "/api/logout", &headers, None).await;
    for socket in all {
        assert_eq!(close_code(socket).await, 4004);
    }
    assert!(stays(elsewhere).await.is_some(), "another device's stays");
}

/// A new PIN and a removal end the sockets of that person, a pass's too on
/// a removal, and nobody else's.
#[tokio::test]
async fn a_new_pin_and_a_removal_close_the_sockets() {
    let (_dir, state, api) = site();
    state.set_roster(Some(roster_without("main", &[])));
    let port = served(&state).await;
    let uri = "/ws/member1?proto=3";
    let cookie = logged_in(&api, "member1", MEMBER_PIN).await;
    let member = open(port, uri, &[("cookie", &cookie)]).await.unwrap();
    let engineer = pass_cookie("engineer");
    let engineers = open(port, uri, &[("cookie", &engineer)]).await.unwrap();
    state.pin_store.set("member1", NEW_PIN).unwrap();
    assert_eq!(close_code(member).await, 4004);
    let cookie = logged_in(&api, "member1", NEW_PIN).await;
    let passes = pass_cookie("member1");
    let theirs = [
        open(port, uri, &[("cookie", &cookie)]).await.unwrap(),
        open(port, uri, &[("cookie", &passes)]).await.unwrap(),
    ];
    // Only the people here: `roster_watch` closes the pages by itself.
    state.set_roster(Some(roster_without("main", &["member1"])));
    for socket in theirs {
        assert_eq!(close_code(socket).await, 4004);
    }
    assert!(stays(engineers).await.is_some(), "the engineer's stays");
}

/// A soak of two hours outlives its pass: its socket stays, but a new one
/// is not opened with it. A login beside the pass does not hold a socket.
#[tokio::test]
async fn a_socket_outlives_the_pass_that_opened_it_and_no_login() {
    let (_dir, state, api) = site();
    let port = served(&state).await;
    let key = iem_core::pass_key::pass_key(crate::routes::api_tests::SECRET).unwrap();
    let short = wstack_login::pass(&key, "engineer", Duration::from_secs(2));
    let short = format!("{COOKIE}={short}");
    let uri = "/ws/member1?proto=3";
    let headers = [("cookie", short.as_str())];
    let socket = open(port, uri, &headers).await.unwrap();
    let socket = stays(socket).await.expect("open past the pass's end");
    assert_eq!(open(port, uri, &headers).await.err(), Some(401));
    drop(socket);
    // A login that ended is not held by the end of a pass.
    let login = logged_in(&api, "engineer", ENGINEER_PIN).await;
    let long = pass("engineer");
    let both = format!("{login}; __Host-{COOKIE}={long}");
    let headers: HeaderMap = [(header::COOKIE, both.parse().unwrap())]
        .into_iter()
        .collect();
    assert!(!only_a_pass(&state, &headers));
    let alone: HeaderMap = [(header::COOKIE, short.parse().unwrap())]
        .into_iter()
        .collect();
    assert!(!only_a_pass(&state, &alone), "over already");
    let alone: HeaderMap = [(header::COOKIE, pass_cookie("engineer").parse().unwrap())]
        .into_iter()
        .collect();
    assert!(only_a_pass(&state, &alone));
}

/// The longest soak of `sudo-lines.txt` is two hours, and so is its pass: a
/// pass's socket stays ten minutes longer, and no more.
#[test]
fn a_passes_socket_ends_ten_minutes_after_the_longest_pass() {
    assert_eq!(PASS_SOCKET, Duration::from_secs(7_800));
}

#[tokio::test]
async fn a_socket_opens_only_to_who_may() {
    let (_dir, state, api) = site();
    let port = served(&state).await;
    let member = logged_in(&api, "member1", MEMBER_PIN).await;
    let host = format!("127.0.0.1:{port}");
    let own = format!("http://{host}");
    let page = "/ws/member1?proto=3";
    for (path, cookie, origin, want) in [
        (page, "", &*own, 401),
        ("/ws/member2?proto=3", &*member, &*own, 403),
        ("/ws/audio", &*member, &*own, 403),
        ("/ws/talkback?talk=ab", &*member, &*own, 403),
        ("/ws/audio", "", &*own, 401),
        ("/ws/talkback?talk=ab", "", &*own, 401),
        // The cookie comes by itself also for the page of another server.
        (page, &*member, "http://other.example.org", 403),
    ] {
        // Without `audio` listen and talkback answer everybody 404.
        let is_there = path.contains("proto=") || cfg!(feature = "audio");
        let want = if is_there { want } else { 404 };
        let headers = [("cookie", cookie), ("origin", origin)];
        let refused = open(port, path, &headers).await.err();
        assert_eq!(refused, Some(want), "{path} {origin}");
    }
    let headers = [("cookie", &*member), ("origin", &*own)];
    assert!(open(port, page, &headers).await.is_ok());
}

/// Stands in for the login token of a page before #189.
const PLACEHOLDER: &str = "old";

/// A page that was open during the update to #189 comes back with its token
/// in the address: it is told to load anew, whatever the token is.
#[tokio::test]
async fn a_page_from_before_the_update_is_told_to_reload() {
    let (_dir, state, _api) = site();
    let port = served(&state).await;
    let path = format!("/ws/member1?token={PLACEHOLDER}&proto=3");
    let socket = open(port, &path, &[]).await.unwrap();
    assert_eq!(close_code(socket).await, 4001);
}

/// Before it opens that socket it asks for the band, after failed ones for
/// its mixer, with its token as a header. A 401 would send it to its own
/// login, which has no server any more.
#[tokio::test]
async fn a_page_from_before_the_update_is_not_sent_to_its_login() {
    let (_dir, _state, api) = site();
    for (uri, want) in [
        ("/api/lineup?page=member1", StatusCode::NO_CONTENT),
        ("/api/mixer/member1", StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let old = [("authorization", PLACEHOLDER)];
        let resp = send(&api, "GET", uri, &old, None).await;
        assert_eq!(resp.status(), want, "{uri}");
        assert_eq!(get(&api, uri, "").await, StatusCode::UNAUTHORIZED, "{uri}");
    }
}

/// Only our own page can send a login: a foreign one may send no JSON
/// without a question first, which is not answered for it
/// (`app_router_tests`).
#[tokio::test]
async fn a_login_is_json() {
    let (_dir, _state, api) = site();
    let body = format!(r#"{{"who":"member1","pin":"{MEMBER_PIN}"}}"#);
    let request = Request::post("/api/login")
        .header("content-type", "text/plain")
        .body(Body::from(body))
        .unwrap();
    let resp = api.clone().oneshot(request).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(resp.headers().get("set-cookie").is_none());
}

/// The close is read although an answer to a ping before it finds nobody.
#[tokio::test]
async fn a_close_behind_a_ping_is_read_after_the_other_end_went() {
    use tungstenite::Message;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (gone, went) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut server = tungstenite::accept(listener.accept().unwrap().0).unwrap();
        for ping in [1, 2, 3] {
            server.send(Message::Ping(vec![ping].into())).unwrap();
        }
        let frame = tungstenite::protocol::CloseFrame {
            code: 4004.into(),
            reason: "".into(),
        };
        server.send(Message::Close(Some(frame))).unwrap();
        drop(server);
        gone.send(()).unwrap();
    });
    let socket = open(port, "/", &[]).await.unwrap();
    went.recv().unwrap();
    assert_eq!(close_code(socket).await, 4004);
}
