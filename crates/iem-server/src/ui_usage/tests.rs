use super::*;
use crate::routes::api_tests::{app, call, pass};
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
            Sender::Band,
            t1,
            &utc,
        )
        .unwrap();
    store
        .append(&[event("mute", 0)], Sender::Band, t2, &utc)
        .unwrap();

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
            Sender::Band,
            at("2026-12-10T23:00:01Z"),
            &east,
        )
        .unwrap();
    let days: Vec<Date> = store
        .files
        .days()
        .unwrap()
        .into_iter()
        .map(|(d, _)| d)
        .collect();
    assert_eq!(days, [day("2026-12-10"), day("2026-12-11")]);
    assert_eq!(store.summary(day("2026-12-11"), 400).unwrap()[0].days, 2);
}

#[test]
fn an_impossible_age_is_cut_to_an_hour() {
    let dir = tempfile::tempdir().unwrap();
    let store = UsageStore::new(dir.path());
    let now = at("2026-12-10T18:00:00Z");
    store
        .append(
            &[event("mute", u64::MAX)],
            Sender::Band,
            now,
            &TimeZone::UTC,
        )
        .unwrap();
    let rows = store.summary(day("2026-12-10"), 1).unwrap();
    assert_eq!(rows[0].first_ms, now.as_millisecond() - 3_600_000);
}

#[test]
fn a_new_day_prunes_what_is_older_than_400_days() {
    let dir = tempfile::tempdir().unwrap();
    let store = UsageStore::new(dir.path());
    std::fs::create_dir_all(&store.files.dir).unwrap();
    // 2026-12-10 is day 400 counted from 2025-11-06.
    for name in ["2025-11-05.jsonl", "2025-11-06.jsonl", "notes.txt"] {
        std::fs::write(store.files.dir.join(name), "").unwrap();
    }
    store
        .append(
            &[event("mute", 0)],
            Sender::Band,
            at("2026-12-10T12:00:00Z"),
            &TimeZone::UTC,
        )
        .unwrap();
    let days: Vec<Date> = store
        .files
        .days()
        .unwrap()
        .into_iter()
        .map(|(d, _)| d)
        .collect();
    assert_eq!(days, [day("2025-11-06"), day("2026-12-10")]);
    assert!(store.files.dir.join("notes.txt").exists());
}

#[test]
fn a_full_day_takes_no_more_and_the_next_day_does() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = UsageStore::new(dir.path());
    let now = at("2026-12-10T12:00:00Z");
    let utc = TimeZone::UTC;
    assert_eq!(
        store
            .append(&[event("mute", 0)], Sender::Band, now, &utc)
            .unwrap(),
        1
    );
    let line = std::fs::metadata(store.files.file(day("2026-12-10")))
        .unwrap()
        .len();
    store.files.max_day_bytes = 2 * line;
    assert_eq!(
        store
            .append(&[event("mute", 0)], Sender::Band, now, &utc)
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .append(&[event("mute", 0)], Sender::Band, now, &utc)
            .unwrap(),
        0
    );
    let next = at("2026-12-11T12:00:00Z");
    assert_eq!(
        store
            .append(&[event("mute", 0)], Sender::Band, next, &utc)
            .unwrap(),
        1
    );
    assert_eq!(store.summary(day("2026-12-11"), 400).unwrap()[0].count, 3);
}

#[test]
fn no_use_yet_is_an_empty_summary_and_an_unreadable_log_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let store = UsageStore::new(dir.path());
    assert_eq!(store.summary(day("2026-12-10"), 1).unwrap(), []);
    // A file where the folder belongs.
    std::fs::write(&store.files.dir, "").unwrap();
    assert!(store.summary(day("2026-12-10"), 1).is_err());
}

#[test]
fn a_line_cut_short_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let store = UsageStore::new(dir.path());
    store
        .append(
            &[event("mute", 0)],
            Sender::Band,
            at("2026-12-10T12:00:00Z"),
            &TimeZone::UTC,
        )
        .unwrap();
    let path = store.files.file(day("2026-12-10"));
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}{}", &text[..20])).unwrap();
    assert_eq!(store.summary(day("2026-12-10"), 1).unwrap()[0].count, 1);
    // The next use starts a line of its own.
    store
        .append(
            &[event("mute", 0)],
            Sender::Band,
            at("2026-12-10T13:00:00Z"),
            &TimeZone::UTC,
        )
        .unwrap();
    assert_eq!(store.summary(day("2026-12-10"), 1).unwrap()[0].count, 2);
}

#[test]
fn an_old_day_that_cannot_be_pruned_stops_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = UsageStore::new(dir.path());
    // A folder: `remove_file` refuses it.
    std::fs::create_dir_all(store.files.dir.join("2020-01-01.jsonl")).unwrap();
    let now = at("2026-12-10T12:00:00Z");
    let stored = store.append(&[event("mute", 0)], Sender::Band, now, &TimeZone::UTC);
    assert_eq!(stored.unwrap(), 1);
}

#[tracing_test::traced_test]
#[test]
fn strangers_fill_only_their_part_of_a_day_and_each_full_part_is_logged_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = UsageStore::new(dir.path());
    let utc = TimeZone::UTC;
    let now = at("2026-12-10T12:00:00Z");
    let one = [event("mute", 0)];
    assert_eq!(store.append(&one, Sender::Public, now, &utc).unwrap(), 1);
    let line = std::fs::metadata(store.files.file(day("2026-12-10")))
        .unwrap()
        .len();
    store.max_public_bytes = 2 * line;
    assert_eq!(store.append(&one, Sender::Public, now, &utc).unwrap(), 1);
    for _ in 0..3 {
        assert_eq!(store.append(&one, Sender::Public, now, &utc).unwrap(), 0);
    }
    assert_eq!(store.append(&one, Sender::Band, now, &utc).unwrap(), 1);
    // The whole day full is news of its own.
    store.files.max_day_bytes = 3 * line;
    for _ in 0..2 {
        assert_eq!(store.append(&one, Sender::Band, now, &utc).unwrap(), 0);
    }
    logs_assert(|lines: &[&str]| {
        match lines.iter().filter(|l| l.contains("no room left")).count() {
            2 => Ok(()),
            n => Err(format!("logged {n} times")),
        }
    });
    // A new day, new room.
    let next = at("2026-12-11T12:00:00Z");
    assert_eq!(store.append(&one, Sender::Public, next, &utc).unwrap(), 1);
}

fn body(n: usize, page: &str, control: &str) -> String {
    let one = format!(r#"{{"age_ms":0,"page":"{page}","control":"{control}","kind":"click"}}"#);
    format!("[{}]", vec![one; n].join(","))
}

#[tokio::test]
async fn a_mixer_page_needs_a_login_and_only_the_engineer_reads() {
    let dir = tempfile::tempdir().unwrap();
    let (_s, app) = app(dir.path());
    let member = pass("member1");
    for (bearer, page, want) in [
        (None, "/login", StatusCode::NO_CONTENT),
        (None, "/", StatusCode::NO_CONTENT),
        (None, "/:member", StatusCode::UNAUTHORIZED),
        (None, "/engineer", StatusCode::UNAUTHORIZED),
        // The browser sends a login that is over by itself: nobody's.
        (Some("over"), "/login", StatusCode::NO_CONTENT),
        (Some("over"), "/:member", StatusCode::UNAUTHORIZED),
        (Some(member.as_str()), "/:member", StatusCode::NO_CONTENT),
    ] {
        let post = body(1, page, "mute");
        let (status, _) = call(&app, Method::POST, PATH, bearer, Some(&post)).await;
        assert_eq!(status, want, "{page} {}", bearer.is_some());
    }
    let gone = pass("nobody");
    let (status, _) = call(
        &app,
        Method::POST,
        PATH,
        Some(&gone),
        Some(&body(1, "/:member", "mute")),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    assert_eq!(
        call(&app, Method::GET, PATH, None, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&app, Method::GET, PATH, Some(&member), None).await.0,
        StatusCode::FORBIDDEN
    );
    let engineer = pass("engineer");
    let (status, rows) = call(&app, Method::GET, PATH, Some(&engineer), None).await;
    assert_eq!(status, StatusCode::OK);
    let mut pages: Vec<&str> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["page"].as_str().unwrap())
        .collect();
    pages.sort_unstable();
    assert_eq!(pages, ["/", "/:member", "/login"]);
    // "/login" twice: without a login and with one that is over.
    assert_eq!(
        (&rows[0]["count"], &rows[0]["days"]),
        (&2.into(), &1.into())
    );
}

#[tokio::test]
async fn a_post_that_is_no_page_s_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (_s, app) = app(dir.path());
    for (body, want) in [
        (body(1, "/", "Not An Id"), StatusCode::BAD_REQUEST),
        (body(MAX_BATCH + 1, "/", "mute"), StatusCode::BAD_REQUEST),
        (
            body(1, "/member1", "mute"),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (body(400, "/", "mute"), StatusCode::PAYLOAD_TOO_LARGE),
        (
            body(MAX_BATCH, "/", &"a".repeat(48)),
            StatusCode::NO_CONTENT,
        ),
    ] {
        let (status, _) = call(&app, Method::POST, PATH, None, Some(&body)).await;
        assert_eq!(status, want, "{}", &body[..60]);
    }
}
