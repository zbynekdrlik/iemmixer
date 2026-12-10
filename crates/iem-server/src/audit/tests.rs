//! The audit log (#153): control names, coalescing, the files, the device,
//! and every door a change goes through, against the real engine.

use super::*;

use axum::body::Body;
use axum::http::{Method, Request};
use iem_engine_proto::{
    Cmd, Eq as EqState, EqTarget, GroupId, InputId, InputState, Level, MixId, Source,
};
use serde_json::json;
use tower::util::ServiceExt;

use crate::routes::api_tests::{SECRET, app, call, router, token};

fn level(mix: &str, input: &str, gain: Option<f64>, pan: Option<f64>) -> Cmd {
    Cmd::SetLevel {
        mix: MixId::new(mix),
        source: Source::Input(InputId::new(input)),
        gain_db: gain,
        pan,
        muted: None,
    }
}

fn controls(keys: &[Key]) -> Vec<String> {
    keys.iter().map(Key::control).collect()
}

#[test]
fn every_command_names_the_fields_it_sets_once() {
    let cmds = vec![
        Cmd::Batch {
            ops: vec![
                level("member3", "keys", Some(-6.0), Some(0.5)),
                level("member3", "keys", Some(-5.0), None),
            ],
        },
        Cmd::SetMix {
            mix: MixId::new("member3"),
            volume_db: Some(-1.0),
            muted: Some(true),
        },
        Cmd::SetGroup {
            mix: MixId::new("member3"),
            group: GroupId::new("stems"),
            gain_db: Some(1.0),
            muted: Some(false),
        },
        Cmd::SetEq {
            target: EqTarget::Group {
                mix: MixId::new("member3"),
                group: GroupId::new("stems"),
            },
            eq: EqState::default(),
        },
        Cmd::SetEq {
            target: EqTarget::Mix(MixId::new("member3")),
            eq: EqState::default(),
        },
        Cmd::SetEq {
            target: EqTarget::Input(InputId::new("mic1")),
            eq: EqState::default(),
        },
        Cmd::SetLimiter {
            mix: MixId::new("member3"),
            enabled: Some(true),
            limit_db: Some(-3.0),
        },
        Cmd::SetInput {
            input: InputId::new("mic1"),
            trim_db: Some(2.0),
            muted: Some(true),
            processing: Some(false),
        },
        Cmd::SetSolo {
            mix: MixId::new("member3"),
            sources: vec![],
        },
        Cmd::SetLevel {
            mix: MixId::new("member3"),
            source: Source::Mix(MixId::new("member2")),
            gain_db: None,
            pan: None,
            muted: Some(true),
        },
        Cmd::Ping,
        Cmd::ResetLimiterStats {
            mix: MixId::new("member3"),
        },
    ];
    assert_eq!(
        controls(&touched(&cmds)),
        [
            "level/member3/keys/gain_db",
            "level/member3/keys/pan",
            "mix/member3/volume_db",
            "mix/member3/muted",
            "group/member3/stems/gain_db",
            "group/member3/stems/muted",
            "group/member3/stems/eq",
            "mix/member3/eq",
            "input/mic1/eq",
            "mix/member3/limiter_enabled",
            "mix/member3/limit_db",
            "input/mic1/trim_db",
            "input/mic1/muted",
            "input/mic1/processing",
            "solo/member3",
            "level/member3/member2/muted",
        ]
    );
    // Only the fields a command sets.
    let only = |c: Cmd| controls(&touched(&[c]));
    assert_eq!(
        only(level("m", "i", None, Some(0.1))),
        ["level/m/i/pan"],
        "a pan alone"
    );
    assert!(
        only(Cmd::SetMix {
            mix: MixId::new("m"),
            volume_db: None,
            muted: None
        })
        .is_empty()
    );
    assert!(
        only(Cmd::SetGroup {
            mix: MixId::new("m"),
            group: GroupId::new("g"),
            gain_db: None,
            muted: None
        })
        .is_empty()
    );
    assert!(
        only(Cmd::SetLimiter {
            mix: MixId::new("m"),
            enabled: None,
            limit_db: None
        })
        .is_empty()
    );
    assert_eq!(
        only(Cmd::SetInput {
            input: InputId::new("i"),
            trim_db: None,
            muted: None,
            processing: Some(true)
        }),
        ["input/i/processing"]
    );
}

#[test]
fn a_field_reads_its_value_and_null_when_the_state_lacks_it() {
    let mut state = MixState::default();
    let mix = MixId::new("member3");
    let m = state.mixes.entry(mix.clone()).or_default();
    m.inputs.insert(
        InputId::new("keys"),
        Level {
            gain_db: -6.0,
            pan: 0.86,
            muted: true,
        },
    );
    m.out.volume_db = -2.0;
    m.out.limiter.limit_db = -4.0;
    m.out.limiter.enabled = false;
    m.groups.insert(
        GroupId::new("stems"),
        iem_engine_proto::MixGroup {
            gain_db: 3.0,
            muted: true,
            eq: EqState::default(),
        },
    );
    state.inputs.insert(
        InputId::new("mic1"),
        InputState {
            trim_db: 5.0,
            processing: false,
            muted: true,
            eq: EqState::default(),
        },
    );
    let mut transient = iem_engine_proto::Transient::default();
    transient.solo.push(iem_engine_proto::Solo {
        mix: mix.clone(),
        sources: vec![Source::Input(InputId::new("keys"))],
    });
    let keys = |id: &str| Source::Input(InputId::new(id));
    use fields::{GroupField as G, InputField as I, LevelField as L, OutField as O};
    let read = |k: Key| k.read(&state, &transient);
    assert_eq!(
        read(Key::Level(mix.clone(), keys("keys"), L::Gain)),
        json!(-6.0)
    );
    assert_eq!(
        read(Key::Level(mix.clone(), keys("keys"), L::Pan)),
        json!(0.86)
    );
    assert_eq!(
        read(Key::Level(mix.clone(), keys("keys"), L::Muted)),
        json!(true)
    );
    assert_eq!(
        read(Key::Level(mix.clone(), keys("mic9"), L::Gain)),
        Value::Null
    );
    assert_eq!(read(Key::Out(mix.clone(), O::Volume)), json!(-2.0));
    assert_eq!(read(Key::Out(mix.clone(), O::Muted)), json!(false));
    assert_eq!(read(Key::Out(mix.clone(), O::LimiterEnabled)), json!(false));
    assert_eq!(read(Key::Out(mix.clone(), O::LimitDb)), json!(-4.0));
    assert_eq!(
        read(Key::Out(mix.clone(), O::Eq)),
        serde_json::to_value(EqState::default()).unwrap()
    );
    let g = GroupId::new("stems");
    assert_eq!(
        read(Key::Group(mix.clone(), g.clone(), G::Gain)),
        json!(3.0)
    );
    assert_eq!(
        read(Key::Group(mix.clone(), g.clone(), G::Muted)),
        json!(true)
    );
    assert!(read(Key::Group(mix.clone(), g, G::Eq)).is_object());
    let i = InputId::new("mic1");
    assert_eq!(read(Key::Input(i.clone(), I::Trim)), json!(5.0));
    assert_eq!(read(Key::Input(i.clone(), I::Muted)), json!(true));
    assert_eq!(read(Key::Input(i.clone(), I::Processing)), json!(false));
    assert!(read(Key::Input(i, I::Eq)).is_object());
    assert_eq!(read(Key::Solo(mix.clone())), json!(["keys"]));
    assert_eq!(read(Key::Solo(MixId::new("member4"))), json!([]));
    assert_eq!(
        read(Key::Out(MixId::new("member4"), O::Volume)),
        Value::Null
    );
    // Whose mix a field is.
    assert_eq!(Key::Solo(mix.clone()).mix(), Some(&mix));
    assert_eq!(Key::Input(InputId::new("mic1"), I::Trim).mix(), None);
}

#[test]
fn an_import_is_compared_field_by_field() {
    let mut before = MixState::default();
    before
        .mixes
        .entry(MixId::new("member3"))
        .or_default()
        .inputs
        .insert(
            InputId::new("keys"),
            Level {
                gain_db: -6.0,
                pan: 0.86,
                muted: false,
            },
        );
    let mut after = before.clone();
    let m = after.mixes.get_mut(&MixId::new("member3")).unwrap();
    m.inputs.get_mut(&InputId::new("keys")).unwrap().pan = 0.0;
    m.groups.insert(GroupId::new("stems"), Default::default());
    after
        .inputs
        .insert(InputId::new("mic1"), InputState::default());
    let found: Vec<(String, Value, Value)> = diff(&before, &after)
        .into_iter()
        .map(|(k, o, n)| (k.control(), o, n))
        .collect();
    let names: Vec<&str> = found.iter().map(|(c, ..)| c.as_str()).collect();
    assert!(names.contains(&"level/member3/keys/pan"), "{names:?}");
    assert!(!names.contains(&"level/member3/keys/gain_db"), "unchanged");
    assert!(
        names.contains(&"group/member3/stems/gain_db"),
        "new in after"
    );
    assert!(names.contains(&"input/mic1/trim_db"), "a new input");
    let pan = found
        .iter()
        .find(|(c, ..)| c == "level/member3/keys/pan")
        .unwrap();
    assert_eq!((&pan.1, &pan.2), (&json!(0.86), &json!(0.0)));
    assert!(diff(&before, &before).is_empty());
    // A field only `before` has is a change to null.
    let gone = diff(&after, &before);
    assert!(
        gone.iter()
            .any(|(k, _, n)| k.control() == "input/mic1/muted" && n.is_null())
    );
}

fn entry(control: &str, old: Value, new: Value, ts_ms: i64) -> Entry {
    Entry {
        ts_ms,
        last_ms: ts_ms,
        via: Via::Ws,
        sub: "member3".into(),
        engineer: false,
        session: Some(1),
        page: Some("member3".into()),
        person: Some("member3".into()),
        lineup: None,
        control: control.into(),
        old,
        new,
        device: Device::default(),
    }
}

#[test]
fn a_gesture_is_one_entry_once_it_is_quiet() {
    let r = Recorder::default();
    let t0 = Instant::now();
    let ms = Duration::from_millis;
    for (i, v) in [-10.0, -8.0, -4.0].iter().enumerate() {
        let old = json!(-12.0 + 2.0 * i as f64);
        r.note(
            1,
            entry("level/m/k/gain_db", old, json!(v), 100 + i as i64),
            t0 + ms(100 * i as u64),
        );
    }
    // Another session's change of the same control is its own.
    r.note(
        2,
        entry("level/m/k/gain_db", json!(-4.0), json!(-3.0), 500),
        t0 + ms(500),
    );
    assert!(
        r.due(t0 + ms(200) + QUIET - ms(1)).is_empty(),
        "still moving"
    );
    let due = r.due(t0 + ms(200) + QUIET);
    assert_eq!(due.len(), 1);
    assert_eq!(
        (&due[0].old, &due[0].new),
        (&json!(-12.0), &json!(-4.0)),
        "first old, last new"
    );
    assert_eq!((due[0].ts_ms, due[0].last_ms), (100, 102));
    assert_eq!(r.due(t0 + ms(500) + QUIET).len(), 1, "the second session's");
    assert!(r.due(t0 + ms(10_000)).is_empty(), "written once");
}

#[test]
fn a_gesture_back_where_it_started_is_no_entry_and_an_event_always_is() {
    let r = Recorder::default();
    let t0 = Instant::now();
    r.note(1, entry("level/m/k/pan", json!(0.0), json!(0.5), 1), t0);
    r.note(1, entry("level/m/k/pan", json!(0.5), json!(0.0), 2), t0);
    r.now(entry("login", Value::Null, Value::Null, 3));
    let due = r.due(t0 + QUIET);
    assert_eq!(due.len(), 1, "{due:?}");
    assert_eq!(due[0].control, "login");
}

#[test]
fn a_session_that_ends_writes_its_own_entries_at_once() {
    let r = Recorder::default();
    let t0 = Instant::now();
    r.note(1, entry("a", json!(1), json!(2), 5), t0);
    r.note(2, entry("b", json!(1), json!(2), 4), t0);
    let ended = r.end(1);
    assert_eq!(
        ended.iter().map(|e| e.control.as_str()).collect::<Vec<_>>(),
        ["a"]
    );
    r.now(entry("c", Value::Null, Value::Null, 1));
    let rest = r.all();
    assert_eq!(
        rest.iter().map(|e| e.control.as_str()).collect::<Vec<_>>(),
        ["c", "b"],
        "oldest first"
    );
}

fn at(day: &str, hour: i8) -> i64 {
    day.parse::<jiff::civil::Date>()
        .unwrap()
        .at(hour, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
        .as_millisecond()
}

#[test]
fn the_files_answer_by_person_control_and_time_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let store = AuditStore::new(dir.path());
    let today = store::day_of(at("2026-12-10", 12));
    let mut by_engineer = entry(
        "level/member3/keys/pan",
        json!(0.86),
        json!(0.0),
        at("2026-12-10", 18),
    );
    by_engineer.sub = "engineer".into();
    by_engineer.engineer = true;
    by_engineer.page = Some("member3".into());
    let mut other = entry(
        "level/member4/keys/pan",
        json!(0.0),
        json!(0.1),
        at("2026-12-09", 10),
    );
    other.person = Some("member4".into());
    other.page = Some("member4".into());
    let mut from_engineer_page = entry(
        "input/mic1/trim_db",
        json!(0.0),
        json!(1.0),
        at("2026-12-08", 10),
    );
    from_engineer_page.person = None;
    from_engineer_page.page = Some("engineer".into());
    let old = entry(
        "level/member3/keys/gain_db",
        json!(-6.0),
        json!(-3.0),
        at("2026-12-08", 9),
    );
    let entries = [
        by_engineer.clone(),
        other.clone(),
        from_engineer_page.clone(),
        old.clone(),
    ];
    assert_eq!(store.append(&entries, today).unwrap(), 4);
    assert!(
        dir.path().join("audit/2026-12-10.jsonl").exists(),
        "UTC day files"
    );

    let q = |q: AuditQuery| store.query(&q).unwrap();
    assert_eq!(
        q(AuditQuery::default()),
        [
            by_engineer.clone(),
            other.clone(),
            from_engineer_page.clone(),
            old.clone()
        ]
    );
    let person = |p: &str| AuditQuery {
        person: Some(p.into()),
        ..AuditQuery::default()
    };
    assert_eq!(q(person("member3")), [by_engineer.clone(), old.clone()]);
    assert_eq!(
        q(person("engineer")),
        [from_engineer_page.clone()],
        "the page counts too"
    );
    let pans = AuditQuery {
        control: Some("/pan".into()),
        ..AuditQuery::default()
    };
    assert_eq!(q(pans), [by_engineer.clone(), other.clone()]);
    let window = AuditQuery {
        from: Some(at("2026-12-08", 10)),
        to: Some(at("2026-12-09", 10)),
        ..AuditQuery::default()
    };
    assert_eq!(
        q(window),
        [other.clone(), from_engineer_page.clone()],
        "both ends inclusive"
    );
    let one = AuditQuery {
        limit: Some(1),
        ..AuditQuery::default()
    };
    assert_eq!(q(one), [by_engineer.clone()]);
    let none = AuditQuery {
        limit: Some(0),
        ..AuditQuery::default()
    };
    assert_eq!(q(none).len(), 1, "at least one");
    let many = AuditQuery {
        limit: Some(MAX_LIMIT + 1),
        ..AuditQuery::default()
    };
    assert_eq!(q(many).len(), 4);

    // A line cut short by a power cut is skipped and swallows nothing.
    let file = dir.path().join("audit/2026-12-10.jsonl");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("{\"ts_ms\":1");
    std::fs::write(&file, text).unwrap();
    let later = entry(
        "solo/member3",
        json!([]),
        json!(["keys"]),
        at("2026-12-10", 19),
    );
    store.append(std::slice::from_ref(&later), today).unwrap();
    assert_eq!(q(person("member3"))[..2], [later, by_engineer]);
}

#[test]
fn old_days_are_pruned_and_a_full_day_takes_no_more() {
    let dir = tempfile::tempdir().unwrap();
    let audit = dir.path().join("audit");
    std::fs::create_dir_all(&audit).unwrap();
    let today: jiff::civil::Date = "2026-12-10".parse().unwrap();
    // 90 days are kept, today included.
    let kept = today.saturating_sub(jiff::ToSpan::days(i64::from(KEEP_DAYS) - 1));
    let gone = kept.yesterday().unwrap();
    for d in [kept, gone] {
        std::fs::write(audit.join(format!("{d}.jsonl")), "").unwrap();
    }
    std::fs::write(audit.join("notes.txt"), "").unwrap();
    let store = AuditStore::new(dir.path());
    // Today's file already there: no pruning (only a new file prunes).
    let e = entry("a", json!(1), json!(2), at("2026-12-10", 1));
    std::fs::write(audit.join("2026-12-10.jsonl"), "").unwrap();
    store.append(std::slice::from_ref(&e), today).unwrap();
    assert!(audit.join(format!("{gone}.jsonl")).exists(), "not yet");
    std::fs::remove_file(audit.join("2026-12-10.jsonl")).unwrap();
    store.append(std::slice::from_ref(&e), today).unwrap();
    assert!(audit.join(format!("{kept}.jsonl")).exists());
    assert!(!audit.join(format!("{gone}.jsonl")).exists());
    assert!(audit.join("notes.txt").exists(), "not a day file");

    let line = serde_json::to_string(&e).unwrap().len() as u64 + 1;
    let small = AuditStore::with_cap(dir.path(), 3 * line);
    let next = entry("a", json!(1), json!(2), at("2026-12-11", 1));
    let day = store::day_of(next.ts_ms);
    let five = vec![next.clone(); 5];
    assert_eq!(small.append(&five, day).unwrap(), 3, "the cap");
    assert_eq!(small.append(&five, day).unwrap(), 0, "full");
    assert_eq!(
        std::fs::metadata(audit.join("2026-12-11.jsonl"))
            .unwrap()
            .len(),
        3 * line
    );
    assert_eq!(MAX_DAY_BYTES, 4 * 1024 * 1024);
    // A full day is warned of once: the appends above did.
    assert!(!small.first_full(day));
    let fresh = AuditStore::new(dir.path());
    assert!(fresh.first_full(day));
    assert!(!fresh.first_full(day));
    assert!(fresh.first_full(day.tomorrow().unwrap()), "another day");
    assert_eq!(KEEP_DAYS, 90);
}

#[test]
fn no_folder_yet_is_no_entry_and_a_folder_that_cannot_be_read_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let store = AuditStore::new(dir.path());
    assert_eq!(store.query(&AuditQuery::default()).unwrap(), []);
    std::fs::write(dir.path().join("audit"), "not a folder").unwrap();
    assert!(store.query(&AuditQuery::default()).is_err());
}

#[test]
fn a_read_opens_only_the_days_of_its_window() {
    let dir = tempfile::tempdir().unwrap();
    let store = AuditStore::new(dir.path());
    let inside = entry("a", json!(1), json!(2), at("2026-12-09", 12));
    store
        .append(std::slice::from_ref(&inside), store::day_of(inside.ts_ms))
        .unwrap();
    // Days that cannot be read, before and after the window.
    for d in ["2026-12-08", "2026-12-10"] {
        std::fs::create_dir(dir.path().join(format!("audit/{d}.jsonl"))).unwrap();
    }
    let window = AuditQuery {
        from: Some(at("2026-12-09", 0)),
        to: Some(at("2026-12-09", 23)),
        ..AuditQuery::default()
    };
    assert_eq!(store.query(&window).unwrap(), [inside]);
    assert!(
        store.query(&AuditQuery::default()).is_err(),
        "the whole log"
    );
}

#[tokio::test]
async fn the_flush_task_writes_what_is_due() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _) = app(dir.path());
    spawn(state.clone());
    state
        .audit
        .recorder
        .now(entry("login", Value::Null, json!("member3"), 1));
    let t0 = Instant::now();
    while state
        .audit
        .store
        .query(&AuditQuery::default())
        .unwrap()
        .is_empty()
    {
        assert!(t0.elapsed() < Duration::from_secs(5), "written within 5 s");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn a_device_id_is_32_lower_case_hex_from_its_cookie() {
    let good = "0123456789abcdef0123456789abcdef";
    assert!(valid_device_id(good));
    assert!(!valid_device_id(&good[1..]));
    assert!(!valid_device_id(&format!("{good}0")));
    assert!(!valid_device_id(&good.to_uppercase()));
    assert!(!valid_device_id("0123456789abcdef0123456789abcdeg"));
    let mut h = HeaderMap::new();
    assert_eq!(device_id(&h), None);
    h.append(
        header::COOKIE,
        HeaderValue::from_static("a=1; iemdev=nothex"),
    );
    assert_eq!(device_id(&h), None, "an id this server never made");
    h.append(
        header::COOKIE,
        HeaderValue::from_str(&format!("x=2;  iemdev={good}")).unwrap(),
    );
    assert_eq!(device_id(&h).as_deref(), Some(good));
}

fn cookie_app() -> Router {
    Router::new()
        .route(
            "/",
            get(|h: HeaderMap| async move { device_id(&h).unwrap_or_default() }),
        )
        .layer(axum::middleware::from_fn(device_cookie))
}

async fn body_text(res: Response) -> String {
    let b = axum::body::to_bytes(res.into_body(), 1 << 16)
        .await
        .unwrap();
    String::from_utf8(b.to_vec()).unwrap()
}

#[tokio::test]
async fn a_browser_without_the_cookie_gets_one_and_keeps_it() {
    let res = cookie_app()
        .oneshot(Request::get("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let set = res.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_string();
    let seen = body_text(res).await;
    assert!(valid_device_id(&seen), "the request carries it: {seen}");
    assert_eq!(
        set,
        format!("iemdev={seen}; Path=/; Max-Age=34560000; HttpOnly; SameSite=Lax")
    );
    // The browser sends it back: no new one.
    let res = cookie_app()
        .oneshot(
            Request::get("/")
                .header(header::COOKIE, format!("iemdev={seen}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(res.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(body_text(res).await, seen);
}

#[test]
fn the_tunnels_client_address_counts_only_from_this_host() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _) = app(dir.path());
    let loopback: IpAddr = [127, 0, 0, 1].into();
    let lan_peer: IpAddr = [192, 0, 2, 7].into();
    let client: IpAddr = [198, 51, 100, 9].into();
    let mut h = HeaderMap::new();
    h.insert(
        "cf-connecting-ip",
        HeaderValue::from_str(&client.to_string()).unwrap(),
    );
    assert_eq!(client_addr(&state, loopback, &h), (client, "tunnel"));
    assert_eq!(
        client_addr(&state, lan_peer, &h),
        (lan_peer, "lan"),
        "a forged header"
    );
    assert_eq!(
        client_addr(&state, loopback, &HeaderMap::new()),
        (loopback, "lan")
    );
    // An IPv6 client keeps its whole address (the login guard keys by /64).
    let v6: IpAddr = "2001:db8::1:2:3:4".parse().unwrap();
    h.insert(
        "cf-connecting-ip",
        HeaderValue::from_str(&v6.to_string()).unwrap(),
    );
    assert_eq!(client_addr(&state, loopback, &h), (v6, "tunnel"));
}

async fn read(api: &Router, bearer: Option<&str>, query: &str) -> (StatusCode, Value) {
    call(api, Method::GET, &format!("{PATH}{query}"), bearer, None).await
}

#[tokio::test]
async fn only_the_engineer_reads_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let (state, api) = app(dir.path());
    state
        .audit
        .recorder
        .now(entry("level/member3/keys/pan", json!(0.5), json!(0.0), 10));
    state
        .audit
        .recorder
        .now(entry("level/member3/keys/gain_db", json!(1), json!(2), 20));
    let (status, _) = read(&api, None, "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = read(&api, Some(&token("member3", false)), "?person=member3").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a member, even their own");
    let eng = token("engineer", true);
    let (status, all) = read(&api, Some(&eng), "").await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert_eq!(
        all.as_array().unwrap().len(),
        2,
        "what was pending is written first"
    );
    let (_, pans) = read(
        &api,
        Some(&eng),
        "?person=member3&control=pan&from=0&to=15&limit=5",
    )
    .await;
    assert_eq!(pans.as_array().unwrap().len(), 1);
    assert_eq!(pans[0]["control"], "level/member3/keys/pan");
    assert_eq!(pans[0]["old"], json!(0.5));
    let (_, none) = read(&api, Some(&eng), "?person=member4").await;
    assert_eq!(none, json!([]));
}

/// The device as a request through the API's router reads it.
async fn device_of(state: &AppState, headers: &[(&str, &str)]) -> Device {
    let api = Router::new()
        .route("/device", get(|d: Device| async move { Json(d) }))
        .with_state(state.clone())
        .layer(axum::extract::connect_info::MockConnectInfo(
            SocketAddr::from(([192, 0, 2, 50], 40000)),
        ));
    let mut req = Request::get("/device");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let res = api.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    serde_json::from_str(&body_text(res).await).unwrap()
}

#[tokio::test]
async fn a_request_names_its_device() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _) = app(dir.path());
    let id = "00112233445566778899aabbccddeeff";
    let long = "x".repeat(300);
    let d = device_of(
        &state,
        &[
            ("user-agent", long.as_str()),
            ("cookie", &format!("iemdev={id}")),
        ],
    )
    .await;
    assert!(d.addr.is_some(), "the peer");
    assert_eq!(d.origin.as_deref(), Some("lan"));
    assert_eq!(d.network.as_deref(), Some("local"));
    assert_eq!(d.agent.as_deref().map(str::len), Some(200), "capped");
    assert_eq!(d.id.as_deref(), Some(id));
    let bare = device_of(&state, &[]).await;
    assert_eq!((bare.agent, bare.id), (None, None));
}

#[cfg(unix)]
mod live {
    use super::*;
    use crate::engine::testkit::EngineHarness;
    use crate::view::Viewer;
    use iem_core::ClientMsg;
    use tokio::sync::mpsc;

    async fn live(h: &EngineHarness) -> (tempfile::TempDir, AppState, Router) {
        let (dir, state) = h.state().await;
        state.config.write().await.jwt_secret = SECRET.into();
        let api = router(state.clone());
        (dir, state, api)
    }

    async fn written(state: &AppState) -> Vec<Entry> {
        state.audit_flush().await;
        state.audit.store.query(&AuditQuery::default()).unwrap()
    }

    fn viewer(sub: &str, engineer: bool) -> Viewer {
        Viewer {
            sub: sub.into(),
            engineer,
        }
    }

    async fn ws(state: &AppState, session: u64, page: &str, v: &Viewer, msg: ClientMsg) {
        let page = state.page(page).unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        crate::mixer_ws::handle(state, session, &page, v, msg, &tx).await;
    }

    fn pan(id: &str, pan: f32) -> ClientMsg {
        ClientMsg::SetPan { id: id.into(), pan }
    }

    #[tokio::test]
    async fn a_members_change_on_their_own_page() {
        let h = EngineHarness::start();
        let (_d, s, _) = live(&h).await;
        let before = s.audit_read(&[Key::Level(
            MixId::new("member3"),
            Source::Input(InputId::new("keys")),
            fields::LevelField::Pan,
        )]);
        ws(
            &s,
            5,
            "member3",
            &viewer("member3", false),
            pan("keys", 0.75),
        )
        .await;
        let found = written(&s).await;
        assert_eq!(found.len(), 1, "{found:?}");
        let e = &found[0];
        assert_eq!(e.control, "level/member3/keys/pan");
        assert_eq!(
            (&e.old, &e.new),
            (&before[0], &json!(0.5)),
            "engine pan −1…1"
        );
        assert_eq!((e.sub.as_str(), e.engineer), ("member3", false));
        assert_eq!(
            (e.page.as_deref(), e.person.as_deref()),
            (Some("member3"), Some("member3"))
        );
        assert_eq!((e.via, e.session), (Via::Ws, Some(5)));
        assert_eq!(e.lineup, None, "legacy mode");
    }

    #[tokio::test]
    async fn the_engineers_change_on_a_members_page_names_the_engineer_and_the_device() {
        let h = EngineHarness::start();
        let (_d, s, _) = live(&h).await;
        let device = Device {
            addr: Some("addr".into()),
            origin: Some("tunnel".into()),
            network: Some("remote".into()),
            agent: Some("phone".into()),
            id: Some("00112233445566778899aabbccddeeff".into()),
        };
        s.audit.connected(9, device.clone());
        ws(
            &s,
            9,
            "member3",
            &viewer("engineer", true),
            pan("keys", 0.25),
        )
        .await;
        let found = written(&s).await;
        assert_eq!(found.len(), 1, "{found:?}");
        let e = &found[0];
        assert_eq!((e.sub.as_str(), e.engineer), ("engineer", true));
        assert_eq!(
            (e.page.as_deref(), e.person.as_deref()),
            (Some("member3"), Some("member3"))
        );
        assert_eq!(e.new, json!(-0.5));
        assert_eq!(e.device, device);
        // The session ends: its device is forgotten.
        s.audit_end(9);
        assert_eq!(
            s.audit.ws_actor(9, &viewer("engineer", true)).device,
            Device::default()
        );
    }

    #[tokio::test]
    async fn a_drag_is_one_entry_first_old_last_new() {
        let h = EngineHarness::start();
        let (_d, s, _) = live(&h).await;
        let v = viewer("member4", false);
        let set = |db: f32| ClientMsg::SetLevel {
            id: "keys".into(),
            level_db: db,
        };
        ws(&s, 3, "member4", &v, set(-20.0)).await;
        s.audit_flush().await;
        for db in [-18.0, -15.0, -12.0, -9.0] {
            ws(&s, 3, "member4", &v, set(db)).await;
        }
        assert!(
            s.audit.recorder.due(Instant::now()).is_empty(),
            "still moving"
        );
        let found = written(&s).await;
        assert_eq!(found.len(), 2, "{found:?}");
        let drag = &found[0];
        assert_eq!(drag.control, "level/member4/keys/gain_db");
        assert_eq!((&drag.old, &drag.new), (&json!(-20.0), &json!(-9.0)));
        // Nothing for a command the engine never got.
        let page = s.page("member4").unwrap();
        let none = s
            .apply(
                &page,
                vec![Cmd::Ping],
                None,
                &Actor::test("member4", false, 3),
            )
            .await;
        assert!(none.is_ok());
        assert_eq!(written(&s).await.len(), 2);
    }

    #[tokio::test]
    async fn a_preset_load_and_a_history_restore_are_the_loaders() {
        let h = EngineHarness::start();
        let (_d, s, api) = live(&h).await;
        let m6 = token("member6", false);
        let set = |db: f64| Cmd::SetLevel {
            mix: MixId::new("member6"),
            source: Source::Input(InputId::new("keys")),
            gain_db: Some(db),
            pan: None,
            muted: None,
        };
        s.engine.request_applied(set(-6.0), None).await.unwrap();
        let body = Some(r#"{"name":"rehearsal"}"#);
        let (status, _) = call(&api, Method::POST, "/api/presets/member6", Some(&m6), body).await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, snap) = call(
            &api,
            Method::POST,
            "/api/snapshots/member6",
            Some(&m6),
            Some("{}"),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{snap}");
        let ts = snap["timestamp"].as_i64().unwrap();

        s.engine.request_applied(set(-20.0), None).await.unwrap();
        let (status, _) = call(
            &api,
            Method::POST,
            "/api/presets/member6/rehearsal/restore",
            Some(&m6),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let found = written(&s).await;
        assert_eq!(found.len(), 1, "the 5-step ramp is one entry: {found:?}");
        let e = &found[0];
        assert_eq!(
            (e.via, e.sub.as_str(), e.engineer),
            (Via::Preset, "member6", false)
        );
        assert_eq!(e.control, "level/member6/keys/gain_db");
        assert_eq!((&e.old, &e.new), (&json!(-20.0), &json!(-6.0)));
        assert_eq!(e.session, None);

        s.engine.request_applied(set(-30.0), None).await.unwrap();
        let eng = token("engineer", true);
        let restore = format!("/api/snapshots/member6/{ts}/restore");
        let (status, _) = call(&api, Method::POST, &restore, Some(&eng), None).await;
        assert_eq!(status, StatusCode::OK);
        let found = written(&s).await;
        let e = &found[0];
        assert_eq!(
            (e.via, e.sub.as_str(), e.engineer),
            (Via::Snapshot, "engineer", true)
        );
        assert_eq!(
            (e.page.as_deref(), e.person.as_deref()),
            (Some("member6"), Some("member6"))
        );
        assert_eq!((&e.old, &e.new), (&json!(-30.0), &json!(-6.0)));
    }

    #[tokio::test]
    async fn a_backup_restore_names_every_field_it_changed() {
        let h = EngineHarness::start();
        let (_d, s, api) = live(&h).await;
        let eng = token("engineer", true);
        let (status, info) =
            call(&api, Method::POST, "/api/backups/capture", Some(&eng), None).await;
        assert_eq!(status, StatusCode::OK, "{info}");
        let name = info["filename"].as_str().unwrap().to_string();
        let centred = Cmd::SetLevel {
            mix: MixId::new("member3"),
            source: Source::Input(InputId::new("keys")),
            gain_db: None,
            pan: Some(0.86),
            muted: None,
        };
        let before = s.audit_before();
        s.engine.request_applied(centred, None).await.unwrap();
        s.audit_flush().await;
        let restore = format!("/api/backups/{name}/restore");
        let (status, r) = call(&api, Method::POST, &restore, Some(&eng), None).await;
        assert_eq!(status, StatusCode::OK, "{r}");
        let found = written(&s).await;
        assert_eq!(found.len(), 1, "only what changed: {found:?}");
        let e = &found[0];
        assert_eq!(
            (e.via, e.sub.as_str(), e.engineer),
            (Via::Restore, "engineer", true)
        );
        assert_eq!(e.control, "level/member3/keys/pan");
        assert_eq!(
            e.new,
            json!(before.mixes[&MixId::new("member3")].inputs[&InputId::new("keys")].pan)
        );
        assert_eq!(e.old, json!(0.86));
        assert_eq!(e.person.as_deref(), Some("member3"));
    }

    #[tokio::test]
    async fn mute_all_is_the_pages_login() {
        let h = EngineHarness::start();
        let (_d, s, api) = live(&h).await;
        let m2 = token("member2", false);
        let body = Some(r#"{"operation":"mute_all"}"#);
        let (status, _) = call(
            &api,
            Method::POST,
            "/api/mixer/member2/batch",
            Some(&m2),
            body,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let found = written(&s).await;
        assert!(!found.is_empty());
        assert!(
            found
                .iter()
                .all(|e| e.via == Via::MuteAll && e.sub == "member2")
        );
        assert!(found.iter().all(|e| e.new == json!(true)), "{found:?}");
    }
}
