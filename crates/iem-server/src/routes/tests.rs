//! The routes' unit tests: private IPs, network mode, the UI's files and the push gate.

use super::*;
use axum::http::header;

#[test]
fn test_is_private_ip_local_ranges() {
    // 10.x.x.x (Class A private)
    assert!(is_private_ip("10.0.0.1"));
    assert!(is_private_ip("10.0.0.10"));
    assert!(is_private_ip("10.255.255.255"));

    // 172.16-31.x.x (Class B private)
    assert!(is_private_ip("172.16.0.1"));
    assert!(is_private_ip("172.31.255.255"));

    // 192.168.x.x (Class C private)
    assert!(is_private_ip("192.168.1.1"));
    assert!(is_private_ip("192.168.0.100"));

    // Loopback
    assert!(is_private_ip("127.0.0.1"));
}

#[test]
fn test_is_private_ip_public_ranges() {
    assert!(!is_private_ip("8.8.8.8"));
    assert!(!is_private_ip("1.1.1.1"));
    assert!(!is_private_ip("203.0.113.50"));
    assert!(!is_private_ip("172.32.0.1")); // Just outside 172.16-31 range
}

#[test]
fn test_is_private_ip_invalid() {
    assert!(!is_private_ip("not_an_ip"));
    assert!(!is_private_ip(""));
}

#[test]
fn test_is_private_ip_ipv6() {
    assert!(is_private_ip("::1")); // loopback
    assert!(!is_private_ip("2001:db8::1")); // documentation range (public)
}

#[test]
fn test_detect_network_mode_matching_ip_is_local() {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("cf-connecting-ip", "203.0.113.50".parse().unwrap());
    let local_ip = Some("203.0.113.50".to_string());
    assert_eq!(detect_network_mode(&headers, &local_ip), "local");
}

#[test]
fn test_detect_network_mode_different_ip_is_remote() {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("cf-connecting-ip", "198.51.100.10".parse().unwrap());
    let local_ip = Some("203.0.113.50".to_string());
    assert_eq!(detect_network_mode(&headers, &local_ip), "remote");
}

#[test]
fn test_detect_network_mode_no_headers_is_local() {
    let headers = axum::http::HeaderMap::new();
    let local_ip = Some("203.0.113.50".to_string());
    assert_eq!(detect_network_mode(&headers, &local_ip), "local");
}

#[test]
fn test_detect_network_mode_no_local_ip_private_is_local() {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("cf-connecting-ip", "10.0.0.100".parse().unwrap());
    assert_eq!(detect_network_mode(&headers, &None), "local");
}

#[test]
fn test_detect_network_mode_no_local_ip_public_is_remote() {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("cf-connecting-ip", "8.8.8.8".parse().unwrap());
    assert_eq!(detect_network_mode(&headers, &None), "remote");
}

#[test]
fn test_detect_network_mode_x_forwarded_for_fallback() {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("x-forwarded-for", "203.0.113.50, 10.0.0.1".parse().unwrap());
    let local_ip = Some("203.0.113.50".to_string());
    // Should use first IP from x-forwarded-for
    assert_eq!(detect_network_mode(&headers, &local_ip), "local");
}

#[test]
fn the_ui_s_addresses_get_the_index_and_the_icon_has_two() {
    use super::static_files::file_for;
    for path in ["/", "/login", "/member1"] {
        assert_eq!(file_for(path), Some("index.html"), "{path}");
    }
    assert_eq!(file_for("/favicon.ico"), Some("icon-192.png"));
    assert_eq!(file_for("/sw.js"), None);
}

/// The answer of the static routes to a GET of `uri`, with the `ETag` the
/// browser has.
async fn page_file(uri: &str, has: Option<&str>) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new(iem_core::Config::default(), dir.path());
    let mut request = Request::builder().uri(uri);
    if let Some(has) = has {
        request = request.header(header::IF_NONE_MATCH, has);
    }
    let request = request.body(Body::empty()).unwrap();
    let app = static_routes().with_state(state);
    let answer = app.oneshot(request).await.unwrap();
    let (parts, body) = answer.into_parts();
    let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
    (parts.status, parts.headers, body.to_vec())
}

/// The UI's index answers `/` and the UI's own addresses alike. It is asked
/// for each time and comes again only when it changed, and it has no header
/// for the CDN, which only the service worker carries.
#[tokio::test]
async fn the_index_answers_the_root_and_the_ui_s_addresses() {
    let mut pages = Vec::new();
    for uri in ["/", "/login", "/member1"] {
        let (status, headers, body) = page_file(uri, None).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
        assert_eq!(headers[header::CACHE_CONTROL], "no-cache", "{uri}");
        assert!(!headers.contains_key("cdn-cache-control"), "{uri}");
        assert!(!body.is_empty(), "{uri}");
        let mark = headers[header::ETAG].to_str().unwrap();
        let (status, _, again) = page_file(uri, Some(mark)).await;
        assert_eq!((status, again.len()), (StatusCode::NOT_MODIFIED, 0));
        pages.push(body);
    }
    assert_eq!(pages[0], pages[1]);
    assert_eq!(pages[0], pages[2], "a member's address gets the index");
}

/// The loader comes with the server, and what is not there is not the index.
#[tokio::test]
async fn the_loader_is_served_and_a_missing_file_is_not_found() {
    let (status, headers, body) = page_file("/wstack-load.js", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers[header::CONTENT_TYPE],
        "text/javascript; charset=utf-8"
    );
    assert!(!body.is_empty());
    let (status, _, body) = page_file("/nothing.js", None).await;
    assert_eq!(
        (status, body.as_slice()),
        (StatusCode::NOT_FOUND, &b"Not found"[..])
    );
}

// ---- Router-level integration tests for POST /api/push/unsubscribe (reaperiem#188) ----
//
// Exercises the full handler with a real `AppState` + axum Router: the
// 200/403/400 contract end to end.

fn cookie_of(sub: &str) -> String {
    format!("{}={}", crate::login::COOKIE, api_tests::pass(sub))
}

fn push_unsubscribe_test_state() -> (AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let config = iem_core::Config {
        jwt_secret: api_tests::SECRET.to_string(),
        ..crate::site_view::tests::test_config()
    };
    let state = AppState::new(config, dir.path());
    (state, dir)
}

fn push_unsubscribe_test_router(state: AppState) -> axum::Router {
    use axum::routing::post;
    axum::Router::new()
        .route("/api/push/unsubscribe", post(push_unsubscribe))
        .with_state(state)
}

#[tokio::test]
async fn push_unsubscribe_engineer_token_returns_200() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let (state, _dir) = push_unsubscribe_test_state();

    // Pre-seed the store with the endpoint we'll ask to remove so the
    // handler does real work.
    {
        let mut store = state.push_store.write().await;
        store
            .add(crate::notify::testing::device("https://fcm.example/abc"))
            .unwrap();
    }

    let cookie = cookie_of("engineer");
    let router = push_unsubscribe_test_router(state.clone());
    let req = Request::builder()
        .method("POST")
        .uri("/api/push/unsubscribe")
        .header("cookie", &cookie)
        .header("content-type", "application/json")
        .body(Body::from(r#"{"endpoint":"https://fcm.example/abc"}"#))
        .unwrap();
    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Side effect: endpoint actually removed.
    let store = state.push_store.read().await;
    assert!(
        store
            .all()
            .iter()
            .all(|s| s.endpoint != "https://fcm.example/abc"),
        "engineer call must remove the endpoint"
    );
}

#[tokio::test]
async fn push_unsubscribe_member_token_returns_403() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let (state, _dir) = push_unsubscribe_test_state();

    let cookie = cookie_of("member1");
    let router = push_unsubscribe_test_router(state);
    let req = Request::builder()
        .method("POST")
        .uri("/api/push/unsubscribe")
        .header("cookie", &cookie)
        .header("content-type", "application/json")
        .body(Body::from(r#"{"endpoint":"https://fcm.example/abc"}"#))
        .unwrap();
    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn push_unsubscribe_no_auth_returns_403() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let (state, _dir) = push_unsubscribe_test_state();

    let router = push_unsubscribe_test_router(state);
    let req = Request::builder()
        .method("POST")
        .uri("/api/push/unsubscribe")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"endpoint":"https://fcm.example/abc"}"#))
        .unwrap();
    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn push_unsubscribe_engineer_with_empty_endpoint_returns_400() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let (state, _dir) = push_unsubscribe_test_state();

    let cookie = cookie_of("engineer");
    let router = push_unsubscribe_test_router(state);
    let req = Request::builder()
        .method("POST")
        .uri("/api/push/unsubscribe")
        .header("cookie", &cookie)
        .header("content-type", "application/json")
        .body(Body::from(r#"{"endpoint":""}"#))
        .unwrap();
    let resp = router.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

/// X10: the raw REAPER passthrough is gone — even an engineer gets 404.
#[tokio::test]
async fn raw_reaper_passthrough_is_gone() {
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use tower::ServiceExt;

    let dir = tempfile::tempdir().unwrap();
    let config = iem_core::Config {
        jwt_secret: api_tests::SECRET.to_string(),
        ..iem_core::Config::default()
    };
    let state = AppState::new(config, dir.path());
    let router = api_routes(state.clone()).with_state(state);
    let cookie = cookie_of("engineer");
    for method in [Method::GET, Method::POST] {
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method.clone())
                    .uri("/api/reaper/_/NTRACK")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{method}");
    }
}

/// `sw.js` takes the part that shows the notifications from here (#207); an
/// old one must not stay in the browser or in the CDN.
#[tokio::test]
async fn the_worker_of_the_notifications_is_given_and_never_kept() {
    let (status, headers, body) = page_file("/wstack-push.js", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, wstack_push::WORKER.as_bytes());
    assert_eq!(headers["cache-control"], "no-cache");
    assert_eq!(headers["cdn-cache-control"], "no-store");
    let kind = headers["content-type"].to_str().unwrap();
    assert!(kind.contains("javascript"), "{kind}");
    let (_, others, _) = page_file("/", None).await;
    assert!(!others.contains_key("cdn-cache-control"));
}
