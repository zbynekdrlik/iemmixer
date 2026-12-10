//! The login and PIN-change handlers' tests: PINs, budgets, and the gate.

use super::*;
use crate::login_guard::{HashGate, HostAddrs, LoginGuard, Origin};
use crate::pin_hash::{PEPPER_LEN, PinHasher};
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::Request;
use axum::routing::post;
use std::sync::Arc;
use tower::util::ServiceExt;

const ENGINEER_PIN: &str = "2468";
const MEMBER_PIN: &str = "1357";
const WRONG_PIN: &str = "9753";
const NEW_PIN: &str = "8642";
const SECRET: &str = "login-test-secret";
const LAN: [u8; 4] = [10, 0, 0, 50];
const LOOPBACK: [u8; 4] = [127, 0, 0, 1];

fn member(id: &str) -> iem_core::SiteMember {
    iem_core::SiteMember {
        id: id.to_string(),
        name: id.to_uppercase(),
        mix: id.to_string(),
    }
}

/// member1 (PIN set), member2 (no PIN yet), engineer; fast test hasher.
async fn test_state(dir: &std::path::Path) -> AppState {
    let config = iem_core::Config {
        jwt_secret: SECRET.to_string(),
        members: vec![member("member1"), member("member2"), member("engineer")],
        ..iem_core::Config::default()
    };
    let mut state = AppState::new(config, dir);
    state.pin_hasher = PinHasher::for_tests([5u8; PEPPER_LEN]);
    let engineer_hash = state.pin_hasher.hash(ENGINEER_PIN);
    let member_hash = state.pin_hasher.hash(MEMBER_PIN);
    {
        let mut store = state.pin_store.write().await;
        store.set_engineer_hash(engineer_hash).unwrap();
        store.set_member_hash("member1", member_hash).unwrap();
    }
    state
}

fn app(state: AppState, peer: [u8; 4]) -> axum::Router {
    axum::Router::new()
        .route("/api/auth", post(login))
        .route("/api/auth/change-pin", post(change_pin))
        .with_state(state)
        .layer(MockConnectInfo(SocketAddr::from((peer, 40000))))
}

async fn post_json(
    app: &axum::Router,
    uri: &str,
    body: serde_json::Value,
    headers: &[(&str, &str)],
) -> Response {
    let mut req = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json");
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    app.clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

async fn login_as(
    app: &axum::Router,
    member: &str,
    pin: &str,
    headers: &[(&str, &str)],
) -> Response {
    post_json(
        app,
        "/api/auth",
        serde_json::json!({ "member": member, "pin": pin }),
        headers,
    )
    .await
}

async fn json_body(resp: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn bearer(member: &str, engineer: bool) -> String {
    let config = iem_core::Config {
        jwt_secret: SECRET.to_string(),
        ..iem_core::Config::default()
    };
    format!(
        "Bearer {}",
        issue_token(&config, member, engineer).unwrap().0.token
    )
}

async fn change(app: &axum::Router, auth: &str, body: serde_json::Value) -> Response {
    post_json(
        app,
        "/api/auth/change-pin",
        body,
        &[("authorization", auth)],
    )
    .await
}

#[tokio::test]
async fn member_pin_logs_the_member_in() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let resp = login_as(&app, "member1", MEMBER_PIN, &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = json_body(resp).await;
    assert_eq!(body["member"], "member1");
    assert_eq!(body["engineer"], false);
}

/// #153: a successful login is in the audit log with its device; a failed
/// one is not.
#[tokio::test]
async fn a_successful_login_is_audited_with_its_device() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path()).await;
    let app = app(state.clone(), LAN);
    let device = "0123456789abcdef0123456789abcdef";
    let cookie = format!("iemdev={device}");
    let headers = [("user-agent", "phone"), ("cookie", cookie.as_str())];
    assert_eq!(
        login_as(&app, "member1", MEMBER_PIN, &headers)
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        login_as(&app, "member2", ENGINEER_PIN, &headers)
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        login_as(&app, "member1", WRONG_PIN, &headers)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    state.audit_flush().await;
    let found = state
        .audit
        .store
        .query(&crate::audit::AuditQuery::default())
        .unwrap();
    let mut seen: Vec<(String, bool, Option<String>, serde_json::Value)> = found
        .iter()
        .map(|e| (e.sub.clone(), e.engineer, e.person.clone(), e.new.clone()))
        .collect();
    seen.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        seen,
        [
            ("engineer".into(), true, None, serde_json::json!("member2")),
            (
                "member1".into(),
                false,
                Some("member1".into()),
                serde_json::json!("member1")
            ),
        ]
    );
    for e in &found {
        assert_eq!(
            (e.control.as_str(), e.via),
            ("login", crate::audit::Via::Login)
        );
        assert_eq!(e.device.id.as_deref(), Some(device));
        assert_eq!(e.device.agent.as_deref(), Some("phone"));
        assert_eq!(e.device.origin.as_deref(), Some("lan"));
    }
}

#[tokio::test]
async fn engineer_pin_works_from_any_member_login() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let body = json_body(login_as(&app, "member1", ENGINEER_PIN, &[]).await).await;
    assert_eq!(body["engineer"], true);
    assert_eq!(body["member"], "engineer");
}

#[tokio::test]
async fn a_member_whose_pin_equals_the_engineers_gets_a_member_session() {
    // A member who picks the engineer's PIN value (about 1 in 10,000) must
    // not get an engineer session from their own login (#72, from #86):
    // their own PIN is the match for their own name.
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path()).await;
    let same = state.pin_hasher.hash(ENGINEER_PIN);
    state
        .pin_store
        .write()
        .await
        .set_member_hash("member1", same)
        .unwrap();
    let app = app(state, LAN);
    let body = json_body(login_as(&app, "member1", ENGINEER_PIN, &[]).await).await;
    assert_eq!(body["engineer"], false);
    assert_eq!(body["member"], "member1");
    // The engineer PIN still opens the engineer from any other member login.
    let body = json_body(login_as(&app, "member2", ENGINEER_PIN, &[]).await).await;
    assert_eq!(body["engineer"], true);
    assert_eq!(body["member"], "engineer");
}

#[tokio::test]
async fn engineer_login_needs_the_engineer_pin() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    assert_eq!(
        login_as(&app, "engineer", MEMBER_PIN, &[]).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login_as(&app, "engineer", ENGINEER_PIN, &[]).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn wrong_pin_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let resp = login_as(&app, "member1", WRONG_PIN, &[]).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(resp).await["code"], "INVALID_PIN");
}

#[tokio::test]
async fn an_empty_pin_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    // member1 and the engineer have PINs, member2 has none yet: an empty
    // PIN opens none of them.
    for member in ["member1", "engineer", "member2"] {
        let resp = login_as(&app, member, "", &[]).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{member}");
        let body = json_body(resp).await;
        assert_eq!(body["code"], "INVALID_PIN", "{member}");
        assert!(body.get("token").is_none(), "{member}: {body}");
    }
}

#[tokio::test]
async fn member_without_a_pin_cannot_log_in() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    assert_eq!(
        login_as(&app, "member2", MEMBER_PIN, &[]).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login_as(&app, "member2", "0000", &[]).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn unknown_member_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    assert_eq!(
        login_as(&app, "member7", MEMBER_PIN, &[]).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn fourth_attempt_after_three_failures_is_throttled_even_with_the_right_pin() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    for _ in 0..3 {
        assert_eq!(
            login_as(&app, "member1", WRONG_PIN, &[]).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let resp = login_as(&app, "member1", MEMBER_PIN, &[]).await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(resp.headers()[header::RETRY_AFTER], "1");
    assert_eq!(json_body(resp).await["code"], "TOO_MANY_ATTEMPTS");
}

#[tokio::test]
async fn failures_of_one_client_do_not_slow_another() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path()).await;
    let first = app(state.clone(), LAN);
    for _ in 0..3 {
        login_as(&first, "member1", WRONG_PIN, &[]).await;
    }
    let other = app(state, [10, 0, 0, 51]);
    assert_eq!(
        login_as(&other, "member1", MEMBER_PIN, &[]).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn tunnel_failures_do_not_slow_lan_logins() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path()).await;
    let tunnel = app(state.clone(), LOOPBACK);
    let cf = [("cf-connecting-ip", "203.0.113.9")];
    for _ in 0..3 {
        assert_eq!(
            login_as(&tunnel, "member1", WRONG_PIN, &cf).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login_as(&tunnel, "member1", MEMBER_PIN, &cf).await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    let lan = app(state, LAN);
    assert_eq!(
        login_as(&lan, "member1", MEMBER_PIN, &[]).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn forged_cf_header_from_a_lan_peer_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    for n in 0..3 {
        let ip = format!("203.0.113.{n}");
        let status = login_as(
            &app,
            "member1",
            WRONG_PIN,
            &[("cf-connecting-ip", ip.as_str())],
        )
        .await
        .status();
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let resp = login_as(
        &app,
        "member1",
        MEMBER_PIN,
        &[("cf-connecting-ip", "203.0.113.99")],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_tunnel_on_the_hosts_own_address_is_keyed_by_its_client() {
    // cloudflared's origin may target the host's LAN address instead of
    // 127.0.0.1: its connections then come from that address.
    const HOST: [u8; 4] = [192, 0, 2, 10];
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state(dir.path()).await;
    state.login_guard = Arc::new(LoginGuard::for_host(HostAddrs::new([
        std::net::IpAddr::from(HOST),
    ])));
    let tunnel = app(state.clone(), HOST);
    let first = [("cf-connecting-ip", "198.51.100.7")];
    for _ in 0..3 {
        assert_eq!(
            login_as(&tunnel, "member1", WRONG_PIN, &first)
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login_as(&tunnel, "member1", MEMBER_PIN, &first)
            .await
            .status(),
        StatusCode::TOO_MANY_REQUESTS,
        "limited per 198.51.100.7"
    );
    let second = [("cf-connecting-ip", "198.51.100.8")];
    assert_eq!(
        login_as(&tunnel, "member1", MEMBER_PIN, &second)
            .await
            .status(),
        StatusCode::OK,
        "another client behind the tunnel"
    );
    assert_eq!(state.login_guard.stats().tunnel_failures, 3);
    // A peer that is not the host: the same header changes nothing.
    let lan = app(state.clone(), [192, 0, 2, 50]);
    assert_eq!(
        login_as(&lan, "member1", MEMBER_PIN, &first).await.status(),
        StatusCode::OK,
        "keyed by its own address, not by the header"
    );
}

#[tokio::test]
async fn success_resets_the_failure_streak() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    for _ in 0..2 {
        login_as(&app, "member1", WRONG_PIN, &[]).await;
    }
    assert_eq!(
        login_as(&app, "member1", MEMBER_PIN, &[]).await.status(),
        StatusCode::OK
    );
    for _ in 0..2 {
        assert_eq!(
            login_as(&app, "member1", WRONG_PIN, &[]).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login_as(&app, "member1", MEMBER_PIN, &[]).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn full_hashing_gate_answers_429_without_counting_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state(dir.path()).await;
    state.hash_gate = Arc::new(HashGate::new(0, 0));
    let app = app(state.clone(), LAN);
    let resp = tokio::time::timeout(
        Duration::from_secs(5),
        login_as(&app, "member1", MEMBER_PIN, &[]),
    )
    .await
    .expect("a full gate answers at once instead of queueing");
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(resp.headers()[header::RETRY_AFTER], "1");
    assert_eq!(state.login_guard.stats().lan_failures, 0);
}

#[tokio::test]
#[tracing_test::traced_test]
async fn exhausting_the_engineer_budget_is_logged() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path()).await;
    let now = Instant::now();
    let client = |last: u8| ClientKey {
        origin: Origin::Lan,
        ip: std::net::IpAddr::from([10, 0, 1, last]),
    };
    for i in 0..30u8 {
        record_failure(&state, &client(i), "member1", now);
    }
    assert!(
        !logs_contain("exhausted the engineer budget"),
        "30 failures stay within the budget"
    );
    record_failure(&state, &client(30), "member1", now);
    assert!(logs_contain("exhausted the engineer budget"));
}

#[test]
fn retry_after_is_whole_seconds_rounded_up() {
    for (wait, expected) in [
        (Duration::from_millis(1), "1"),
        (Duration::from_millis(1001), "2"),
        (Duration::from_secs(60), "60"),
    ] {
        assert_eq!(
            too_many_attempts(wait).headers()[header::RETRY_AFTER],
            expected
        );
    }
}

#[tokio::test]
async fn member_changes_own_pin_with_the_current_pin() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let resp = change(
        &app,
        &bearer("member1", false),
        serde_json::json!({ "old_pin": MEMBER_PIN, "new_pin": NEW_PIN }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        login_as(&app, "member1", NEW_PIN, &[]).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        login_as(&app, "member1", MEMBER_PIN, &[]).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn wrong_current_pin_is_rejected_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let auth = bearer("member1", false);
    for _ in 0..3 {
        let resp = change(
            &app,
            &auth,
            serde_json::json!({ "old_pin": WRONG_PIN, "new_pin": NEW_PIN }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }
    let resp = change(
        &app,
        &auth,
        serde_json::json!({ "old_pin": MEMBER_PIN, "new_pin": NEW_PIN }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn member_token_changes_only_its_own_pin() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let body =
        serde_json::json!({ "old_pin": MEMBER_PIN, "new_pin": NEW_PIN, "member": "member2" });
    assert_eq!(
        change(&app, &bearer("member1", false), body).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        login_as(&app, "member2", NEW_PIN, &[]).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login_as(&app, "member1", NEW_PIN, &[]).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn engineer_resets_a_member_pin_without_the_old_pin() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let resp = change(
        &app,
        &bearer("engineer", true),
        serde_json::json!({ "new_pin": NEW_PIN, "member": "member2" }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        login_as(&app, "member2", NEW_PIN, &[]).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn engineer_can_rotate_the_engineer_pin() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let resp = change(
        &app,
        &bearer("engineer", true),
        serde_json::json!({ "new_pin": NEW_PIN, "member": "engineer" }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        json_body(login_as(&app, "engineer", NEW_PIN, &[]).await).await["engineer"],
        true
    );
    assert_eq!(
        login_as(&app, "engineer", ENGINEER_PIN, &[]).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn new_pin_must_be_four_digits() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let resp = change(
        &app,
        &bearer("member1", false),
        serde_json::json!({ "old_pin": MEMBER_PIN, "new_pin": "12a4" }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn engineer_reset_of_an_unknown_member_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let resp = change(
        &app,
        &bearer("engineer", true),
        serde_json::json!({ "new_pin": NEW_PIN, "member": "member7" }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn change_pin_requires_a_token() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let resp = post_json(
        &app,
        "/api/auth/change-pin",
        serde_json::json!({ "new_pin": NEW_PIN }),
        &[],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

/// The test roster with `active` playing, minus the people in `gone` (who
/// left: removed).
fn roster_without(active: &str, gone: &[&str]) -> crate::roster_state::RosterState {
    let mut r = crate::roster_state::tests::test_roster(active);
    let roster = std::sync::Arc::make_mut(&mut r.roster);
    roster.people.retain(|p| !gone.contains(&p.id.as_str()));
    for l in &mut roster.lineups {
        l.sets.retain(|_, p| !gone.contains(&p.as_str()));
        l.leaders.retain(|p| !gone.contains(&p.as_str()));
    }
    r
}

/// #58: a person of the roster logs in whether or not they play in the band
/// that plays (their page then says which one does); someone who is no
/// person is unknown.
#[tokio::test]
async fn a_person_not_playing_may_log_in() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path()).await;
    state.set_roster(Some(roster_without("youth", &[])));
    let app = app(state, LAN);
    // member1 plays in main only; youth plays.
    let resp = login_as(&app, "member1", MEMBER_PIN, &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(json_body(resp).await["member"], "member1");
    // member10 is a person (no PIN yet): a wrong PIN, not an unknown login.
    assert_eq!(
        login_as(&app, "member10", MEMBER_PIN, &[]).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login_as(&app, "nobody", MEMBER_PIN, &[]).await.status(),
        StatusCode::NOT_FOUND
    );
    // The engineer's tile is the site's.
    let body = json_body(login_as(&app, "engineer", ENGINEER_PIN, &[]).await).await;
    assert_eq!(body["engineer"], true);
}

/// #58: a person the roster no longer holds (removed) logs in nowhere, even
/// with a PIN hash still stored, and their old token changes no PIN.
#[tokio::test]
async fn a_removed_person_may_not() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(dir.path()).await;
    state.set_roster(Some(roster_without("main", &["member1"])));
    let app = app(state, LAN);
    let resp = login_as(&app, "member1", MEMBER_PIN, &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert!(json_body(resp).await.get("token").is_none());
    let resp = change(
        &app,
        &bearer("member1", false),
        serde_json::json!({ "old_pin": MEMBER_PIN, "new_pin": NEW_PIN }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    // The engineer resets no PIN of theirs either.
    let resp = change(
        &app,
        &bearer("engineer", true),
        serde_json::json!({ "member": "member1", "new_pin": NEW_PIN }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    // The others still log in.
    assert_eq!(
        login_as(&app, "member2", ENGINEER_PIN, &[]).await.status(),
        StatusCode::OK
    );
}

/// A bearer token of `member` issued `ago` seconds before now.
fn bearer_issued_ago(member: &str, engineer: bool, ago: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let claims = AuthClaims {
        sub: member.to_string(),
        engineer,
        exp: now + 3600,
        iat: now - ago,
    };
    format!(
        "Bearer {}",
        jwt::encode_hs256(&claims, SECRET.as_bytes()).unwrap()
    )
}

#[tokio::test]
async fn an_engineers_reset_ends_the_members_older_tokens_only() {
    // #72 (from #86): another device that knew the old PIN stays logged in no longer.
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let member1_before = bearer_issued_ago("member1", false, 10);
    let member2_before = bearer_issued_ago("member2", false, 10);
    let resp = change(
        &app,
        &bearer("engineer", true),
        serde_json::json!({ "new_pin": NEW_PIN, "member": "member1" }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let tried = serde_json::json!({ "old_pin": NEW_PIN, "new_pin": MEMBER_PIN });
    assert_eq!(
        change(&app, &member1_before, tried.clone()).await.status(),
        StatusCode::UNAUTHORIZED,
        "member1's token from before the reset is ended"
    );
    // member2's token is untouched: it reaches the PIN check (member2 has no PIN, so 401 INVALID_PIN, not
    // the token's 401): told apart by the error code.
    let other = change(
        &app,
        &member2_before,
        serde_json::json!({ "old_pin": "1111", "new_pin": NEW_PIN }),
    )
    .await;
    assert_eq!(json_body(other).await["code"], "INVALID_PIN");
    // A login with the new PIN gives a token that works.
    let token = json_body(login_as(&app, "member1", NEW_PIN, &[]).await).await["token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        change(&app, &format!("Bearer {token}"), tried)
            .await
            .status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_members_own_change_ends_its_other_tokens_and_hands_back_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let other_device = bearer_issued_ago("member1", false, 10);
    let resp = change(
        &app,
        &bearer_issued_ago("member1", false, 5),
        serde_json::json!({ "old_pin": MEMBER_PIN, "new_pin": NEW_PIN }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = json_body(resp).await;
    assert_eq!(
        (body["member"].as_str(), body["engineer"].as_bool()),
        (Some("member1"), Some(false))
    );
    let fresh = format!("Bearer {}", body["token"].as_str().unwrap());
    let back = serde_json::json!({ "old_pin": NEW_PIN, "new_pin": MEMBER_PIN });
    assert_eq!(
        change(&app, &other_device, back.clone()).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(change(&app, &fresh, back).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn the_engineers_rotation_ends_older_engineer_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let other_device = bearer_issued_ago("engineer", true, 10);
    let resp = change(
        &app,
        &bearer_issued_ago("engineer", true, 5),
        serde_json::json!({ "new_pin": NEW_PIN, "member": "engineer" }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let fresh = format!(
        "Bearer {}",
        json_body(resp).await["token"].as_str().unwrap()
    );
    let reset = serde_json::json!({ "new_pin": WRONG_PIN, "member": "member2" });
    assert_eq!(
        change(&app, &other_device, reset.clone()).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(change(&app, &fresh, reset).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_floor_that_cannot_be_saved_undoes_the_change() {
    // A 500 means nothing changed: the old PIN still logs in, the new one not.
    let dir = tempfile::tempdir().unwrap();
    let app = app(test_state(dir.path()).await, LAN);
    let floor = dir
        .path()
        .join(crate::secrets::SECRETS_DIR)
        .join(crate::token_floor::TOKEN_FLOOR_FILE);
    std::fs::create_dir_all(&floor).unwrap();
    let resp = change(
        &app,
        &bearer("engineer", true),
        serde_json::json!({ "new_pin": NEW_PIN, "member": "member1" }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        login_as(&app, "member1", MEMBER_PIN, &[]).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        login_as(&app, "member1", NEW_PIN, &[]).await.status(),
        StatusCode::UNAUTHORIZED
    );
    // member2 had no PIN: still none.
    let resp = change(
        &app,
        &bearer("engineer", true),
        serde_json::json!({ "new_pin": NEW_PIN, "member": "member2" }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        login_as(&app, "member2", NEW_PIN, &[]).await.status(),
        StatusCode::UNAUTHORIZED
    );
}
