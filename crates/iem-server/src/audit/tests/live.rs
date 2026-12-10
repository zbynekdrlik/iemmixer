//! The audit log against the real engine: every door a change goes through.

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
    // Both may fall in one millisecond: the drag is the one after the first set.
    assert!(
        found
            .iter()
            .all(|e| e.control == "level/member4/keys/gain_db")
    );
    let drag = found
        .iter()
        .find(|e| e.old != json!(-150.0))
        .expect("the drag");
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
    let (status, info) = call(&api, Method::POST, "/api/backups/capture", Some(&eng), None).await;
    assert_eq!(status, StatusCode::OK, "{info}");
    let name = info["filename"].as_str().unwrap().to_string();
    let centred = Cmd::SetLevel {
        mix: MixId::new("member3"),
        source: Source::Input(InputId::new("keys")),
        gain_db: None,
        pan: Some(0.86),
        muted: None,
    };
    let before = s.engine.mirror().state.clone();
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
