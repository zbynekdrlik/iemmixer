use super::*;
use crate::routes::api_tests::{app, call, token};
use axum::http::Method;

fn event(control: &str, age_ms: u64) -> UsageEvent {
    UsageEvent {
        age_ms,
        page: UsagePage::Member,
        control: control.into(),
        kind: UsageKind::Click,
    }
}

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn day(text: &str) -> Date {
    text.parse().unwrap()
}

#[test]
fn the_summary_counts_uses_days_and_the_first_and_last_use() {
    let dir = tempfile::tempdir().unwrap();
    let store = UsageStore::new(dir.path());
    let utc = TimeZone::UTC;
    let (t1, t2) = (at("2026-12-10T18:00:00Z"), at("2026-12-12T18:00:00Z"));
    store
        .append(
            &[event("mute", 0), event("mute", 2000), event("solo", 0)],
            t1,
            &utc,
        )
        .unwrap();
    store.append(&[event("mute", 0)], t2, &utc).unwrap();

    let rows = store.summary(day("2026-12-12"), KEEP_DAYS).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0],
        UsageRow {
            page: UsagePage::Member,
            control: "mute".into(),
            kind: UsageKind::Click,
            count: 3,
            days: 2,
            first_ms: t1.as_millisecond() - 2000,
            last_ms: t2.as_millisecond(),
        }
    );
    assert_eq!((rows[1].control.as_str(), rows[1].count), ("solo", 1));

    // The window's days end with today.
    let two = store.summary(day("2026-12-12"), 2).unwrap();
    assert_eq!((two.len(), two[0].count), (1, 1));
    let three = store.summary(day("2026-12-12"), 3).unwrap();
    assert_eq!((three.len(), three[0].count), (2, 3));
}

#[test]
fn a_use_before_midnight_belongs_to_its_own_local_day() {
    let dir = tempfile::tempdir().unwrap();
    let store = UsageStore::new(dir.path());
    let east = TimeZone::fixed(jiff::tz::offset(1));
    // 00:00:01 local on the 11th; the older use was still on the 10th.
    store
        .append(
            &[event("mute", 5000), event("mute", 0)],
            at("2026-12-10T23:00:01Z"),
            &east,
        )
        .unwrap();
    let days: Vec<Date> = store.days().unwrap().into_iter().map(|(d, _)| d).collect();
    assert_eq!(days, [day("2026-12-10"), day("2026-12-11")]);
    assert_eq!(store.summary(day("2026-12-11"), 400).unwrap()[0].days, 2);
}

#[test]
fn an_impossible_age_is_cut_to_an_hour() {
    let dir = tempfile::tempdir().unwrap();
    let store = UsageStore::new(dir.path());
    let now = at("2026-12-10T18:00:00Z");
    store
        .append(&[event("mute", u64::MAX)], now, &TimeZone::UTC)
        .unwrap();
    let rows = store.summary(day("2026-12-10"), 1).unwrap();
    assert_eq!(rows[0].first_ms, now.as_millisecond() - 3_600_000);
}

#[test]
fn a_new_day_prunes_what_is_older_than_400_days() {
    let dir = tempfile::tempdir().unwrap();
    let store = UsageStore::new(dir.path());
    std::fs::create_dir_all(&store.dir).unwrap();
    // 2026-12-10 is day 400 counted from 2025-11-06.
    for name in ["2025-11-05.jsonl", "2025-11-06.jsonl", "notes.txt"] {
        std::fs::write(store.dir.join(name), "").unwrap();
    }
    store
        .append(
            &[event("mute", 0)],
            at("2026-12-10T12:00:00Z"),
            &TimeZone::UTC,
        )
        .unwrap();
    let days: Vec<Date> = store.days().unwrap().into_iter().map(|(d, _)| d).collect();
    assert_eq!(days, [day("2025-11-06"), day("2026-12-10")]);
    assert!(store.dir.join("notes.txt").exists());
}

#[test]
fn a_full_day_takes_no_more_and_the_next_day_does() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = UsageStore::new(dir.path());
    let now = at("2026-12-10T12:00:00Z");
    let utc = TimeZone::UTC;
    assert_eq!(store.append(&[event("mute", 0)], now, &utc).unwrap(), 1);
    let line = std::fs::metadata(store.file(day("2026-12-10")))
        .unwrap()
        .len();
    store.max_day_bytes = 2 * line;
    assert_eq!(store.append(&[event("mute", 0)], now, &utc).unwrap(), 1);
    assert_eq!(store.append(&[event("mute", 0)], now, &utc).unwrap(), 0);
    let next = at("2026-12-11T12:00:00Z");
    assert_eq!(store.append(&[event("mute", 0)], next, &utc).unwrap(), 1);
    assert_eq!(store.summary(day("2026-12-11"), 400).unwrap()[0].count, 3);
}

#[test]
fn a_line_cut_short_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let store = UsageStore::new(dir.path());
    store
        .append(
            &[event("mute", 0)],
            at("2026-12-10T12:00:00Z"),
            &TimeZone::UTC,
        )
        .unwrap();
    let path = store.file(day("2026-12-10"));
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}{}", &text[..20])).unwrap();
    assert_eq!(store.summary(day("2026-12-10"), 1).unwrap()[0].count, 1);
}

#[tokio::test]
async fn a_page_posts_without_a_token_and_only_the_engineer_reads() {
    let dir = tempfile::tempdir().unwrap();
    let (_s, app) = app(dir.path());
    let body = r#"[{"age_ms":10,"page":"/login","control":"pin-digit","kind":"click"}]"#;
    let (status, _) = call(&app, Method::POST, PATH, None, Some(body)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let read = |bearer: Option<String>| {
        let app = app.clone();
        async move { call(&app, Method::GET, PATH, bearer.as_deref(), None).await }
    };
    assert_eq!(read(None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        read(Some(token("member1", false))).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, rows) = read(Some(token("engineer", true))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rows[0]["page"], "/login");
    assert_eq!(rows[0]["control"], "pin-digit");
    assert_eq!(
        (&rows[0]["count"], &rows[0]["days"]),
        (&1.into(), &1.into())
    );
}

#[tokio::test]
async fn a_post_that_is_no_page_s_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (_s, app) = app(dir.path());
    let one = |page: &str, control: &str| {
        format!(r#"{{"age_ms":0,"page":"{page}","control":"{control}","kind":"click"}}"#)
    };
    let full =
        |n: usize, control: &str| format!("[{}]", vec![one("/:member", control); n].join(","));
    for (body, want) in [
        (full(1, "Not An Id"), StatusCode::BAD_REQUEST),
        (full(MAX_BATCH + 1, "mute"), StatusCode::BAD_REQUEST),
        (
            format!("[{}]", one("/member1", "mute")),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (full(400, "mute"), StatusCode::PAYLOAD_TOO_LARGE),
        (full(MAX_BATCH, &"a".repeat(48)), StatusCode::NO_CONTENT),
    ] {
        let (status, _) = call(&app, Method::POST, PATH, None, Some(&body)).await;
        assert_eq!(status, want, "{}", &body[..80]);
    }
}
