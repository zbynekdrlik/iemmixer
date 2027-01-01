use super::testing::{device, key, paths, sender, serve, service};
use super::*;
use wstack_push::Phone;

/// What the phone shows of each notice (`/wstack-push.js` reads it).
#[test]
fn a_notice_says_what_happened_and_how_loud_it_is() {
    let sos = sos_note("Member 1");
    assert_eq!(sos.title, "IEM Alert: Member 1");
    assert_eq!(sos.text, "Member 1 needs help!");
    assert_eq!(sos.tag.as_deref(), Some("iem-alert"), "as in sw.js");
    let alarm = alarm_note("T", "B");
    assert_eq!((alarm.title.as_str(), alarm.text.as_str()), ("T", "B"));
    for loud in [&sos, &alarm] {
        assert!(loud.stays && loud.urgent && !loud.shakes.is_empty());
        // A press brings the page that is open to the front, as it is.
        assert_eq!(loud.open, None);
    }
    let lineup = lineup_note("Youth band");
    assert_eq!(lineup.title, "Zmena kapely");
    assert_eq!(lineup.text, "Teraz hrá Youth band.");
    assert_eq!(lineup.tag.as_deref(), Some("iem-lineup"));
    assert!(!lineup.stays && lineup.shakes.is_empty());
}

/// The engineer's phone shows every different notice on its own (the
/// alarm unit's and the server's alarms reach the same devices, #9
/// 2026-09-28); the same notice again replaces itself.
#[test]
fn each_different_notice_has_its_own_tag() {
    let tag = |t: &str, b: &str| alarm_note(t, b).tag.unwrap();
    let a = tag("Guard", "the engine stopped");
    assert!(a.starts_with("iem-alarm-"), "{a}");
    let hex = &a["iem-alarm-".len()..];
    assert_eq!(hex.len(), 16, "{a}");
    assert!(hex.bytes().all(|c| c.is_ascii_hexdigit()), "{a}");
    assert_eq!(a, tag("Guard", "the engine stopped"));
    assert_ne!(a, tag("Guard", "the engine started"));
    assert_ne!(a, tag("Guards", "the engine stopped"));
    // Title and body are kept apart: moving text between them changes it.
    assert_ne!(tag("ab", "c"), tag("a", "bc"));
}

/// The predecessor had one push audience, the engineer's devices, and no
/// other kind of notice from the command line (#9 2026-09-28); no
/// band-activity notice exists at all (#38).
#[test]
fn alarm_is_the_only_notice_from_the_command_line() {
    assert_eq!(Audience::parse("alarm"), Some(Audience::Alarm));
    for other in ["band-activity", "engineer", "owner", "all", "Alarm", ""] {
        assert_eq!(Audience::parse(other), None, "{other}");
    }
}

#[tokio::test]
async fn send_to_counts_the_deliveries_and_names_the_ones_that_are_gone() {
    let (base, seen) = service().await;
    let push = sender(&base).unwrap();
    let to: Vec<Device> = ["201", "410", "404", "400"]
        .map(|status| device(&format!("{base}/{status}")))
        .into();
    let mut told = send_to(&push, &to, &Note::new("T", "B"), LONGEST).await;
    told.gone.sort();
    let gone = vec![format!("{base}/404"), format!("{base}/410")];
    assert_eq!(told, Told { sent: 1, gone });
    assert_eq!(paths(&seen), ["/201", "/400", "/404", "/410"]);
}

/// The phone reads what was written for it.
#[tokio::test]
async fn the_phone_reads_the_notice() {
    let (base, seen) = service().await;
    let phone = Phone::new(&format!("{base}/201"));
    let push = sender(&base).unwrap();
    let told = send_to(&push, &[phone.device()], &sos_note("Member 1"), LONGEST).await;
    assert_eq!(told.sent, 1);
    let body = seen.lock().unwrap()[0].1.clone();
    assert!(!body.windows(6).any(|w| w == b"Member"), "not readable");
    // How urgent it is stands in the request, for the service.
    let urgent = false;
    let sos = sos_note("Member 1");
    assert_eq!(phone.read(&body).unwrap(), Note { urgent, ..sos });
}

/// A service that cannot now is asked once more, and not for ever.
#[tokio::test]
async fn a_busy_service_is_asked_once_more() {
    let (base, seen) = service().await;
    let push = sender(&base).unwrap();
    let to = [device(&format!("{base}/503"))];
    let told = send_to(&push, &to, &Note::new("T", "B"), LONGEST).await;
    assert_eq!(told, Told::default());
    assert_eq!(paths(&seen), ["/503", "/503"]);
}

#[test]
fn a_service_that_wants_too_long_is_not_waited_for() {
    let s = Duration::from_secs;
    assert_eq!(wait(Some(s(30)), s(30)), Some(s(30)));
    assert_eq!(wait(Some(s(31)), s(30)), None);
    assert_eq!(wait(None, s(30)), Some(SOON));
}

/// The phone in use is the newest in the list: with more devices than places
/// it is told among the first.
#[tokio::test]
async fn the_newest_device_is_told_first() {
    let (base, seen) = service().await;
    let push = sender(&base).unwrap();
    let mut to = vec![device(&format!("{base}/201")); 4 * AT_ONCE];
    to.push(device(&format!("{base}/202")));
    send_to(&push, &to, &Note::new("T", "B"), LONGEST).await;
    let seen = seen.lock().unwrap();
    let newest = seen.iter().position(|(path, _)| path == "/202");
    assert!(newest.unwrap() < 2 * AT_ONCE, "{newest:?}");
}

/// A bad contact or key costs the notices, never the mixer.
#[test]
fn a_bad_contact_gives_no_sender() {
    assert!(super::sender(Some(key()), "mailto:ops@example.org").is_some());
    assert!(super::sender(Some(key()), "nobody").is_none());
    assert!(super::sender(None, "mailto:ops@example.org").is_none());
}

/// The running server's state for a site in `dir` whose engineer's devices
/// are `endpoints`, all of them at the service `base`.
async fn server(dir: &Path, base: &str, endpoints: &[String]) -> AppState {
    let mut state = AppState::new(iem_core::Config::default(), dir);
    state.push = sender(base);
    {
        let mut store = state.push_store.write().await;
        for e in endpoints {
            store.add(device(e)).unwrap();
        }
    }
    state
}

#[tokio::test]
async fn an_sos_reaches_the_engineers_devices_and_drops_expired_ones() {
    let (base, seen) = service().await;
    let dir = tempfile::tempdir().unwrap();
    let state = server(
        dir.path(),
        &base,
        &[format!("{base}/201"), format!("{base}/410")],
    )
    .await;
    assert_eq!(push_engineers(&state, &sos_note("M")).await, 1);
    assert_eq!(seen.lock().unwrap().len(), 2);
    let left: Vec<String> = state
        .push_store
        .read()
        .await
        .all()
        .iter()
        .map(|s| s.endpoint.clone())
        .collect();
    assert_eq!(left, [format!("{base}/201")], "the expired one is gone");
    // Without a sender nothing is sent.
    let bare = AppState::new(iem_core::Config::default(), dir.path());
    assert_eq!(push_engineers(&bare, &sos_note("M")).await, 0);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

/// #207: the phone in use is the newest in the list. Devices that are slow
/// to answer do not keep its notice waiting.
#[tokio::test]
async fn slow_devices_do_not_hold_up_the_others() {
    let app = axum::Router::new().route(
        "/{n}",
        axum::routing::post(async || {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            axum::http::StatusCode::CREATED
        }),
    );
    let base = serve(app).await;
    let dir = tempfile::tempdir().unwrap();
    let devices: Vec<String> = (0..16).map(|n| format!("{base}/{n}")).collect();
    let state = server(dir.path(), &base, &devices).await;
    let begun = std::time::Instant::now();
    assert_eq!(push_engineers(&state, &sos_note("M")).await, 16);
    let took = begun.elapsed();
    assert!(took < std::time::Duration::from_secs(2), "{took:?}");
}

#[tokio::test]
async fn a_server_alarm_reaches_the_engineers_devices() {
    let (base, seen) = service().await;
    let dir = tempfile::tempdir().unwrap();
    let state = server(
        dir.path(),
        &base,
        &[format!("{base}/201"), format!("{base}/410")],
    )
    .await;
    assert_eq!(push_alarm(&state, "Záloha zlyhala", "B").await, 1);
    assert_eq!(paths(&seen), ["/201", "/410"]);
    assert_eq!(
        state.push_store.read().await.all().len(),
        1,
        "the expired one is gone"
    );
    let empty = tempfile::tempdir().unwrap();
    let none = server(empty.path(), &base, &[]).await;
    assert_eq!(push_alarm(&none, "T", "B").await, 0, "no subscription");
    assert_eq!(paths(&seen).len(), 2);
}

/// The file of the engineer's devices as it stands on the disk.
fn listed(endpoints: &[&str]) -> String {
    let rows: Vec<serde_json::Value> = (endpoints.iter())
        .map(|e| serde_json::json!({"endpoint": e, "p256dh": "k", "auth": "a"}))
        .collect();
    serde_json::to_string(&rows).unwrap()
}

/// A site in a temp directory whose server has run (its runtime secrets
/// exist: a notice only reads them) and whose engineer store holds
/// `endpoints` (the store's own write: marker and file).
fn cli_site(endpoints: &[String]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("iemmixer.toml");
    std::fs::write(&site, "port = 8080\n").unwrap();
    crate::secrets::load_or_create(&dir.path().join(crate::secrets::SECRETS_DIR)).unwrap();
    let mut store = PushStore::load(dir.path());
    for e in endpoints {
        store.add(device(e)).unwrap();
    }
    (dir, site)
}

#[tokio::test]
async fn an_alarm_reaches_the_engineers_devices_and_prunes_nothing() {
    let (base, seen) = service().await;
    let (dir, site) = cli_site(&[format!("{base}/201"), format!("{base}/410")]);
    assert_eq!(
        run_by(&site, Audience::Alarm, "Strážca", "B", |p| p.also(&base))
            .await
            .unwrap(),
        1
    );
    assert_eq!(paths(&seen), ["/201", "/410"]);
    assert_eq!(
        PushStore::read(dir.path()).unwrap().len(),
        2,
        "notify mode only reads: the expired one stays"
    );
}

#[tokio::test]
async fn an_alarm_without_a_subscription_reaches_nobody() {
    let (base, seen) = service().await;
    let (dir, site) = cli_site(&[]);
    assert_eq!(
        run_cli(&site, Audience::Alarm, "Strážca", "B")
            .await
            .unwrap(),
        0
    );
    // A list the server's first start would empty (no marker) is none.
    std::fs::remove_file(dir.path().join("push_subs_v2_migrated")).unwrap();
    std::fs::write(
        dir.path().join("push_subscriptions.json"),
        listed(&[&format!("{base}/201")]),
    )
    .unwrap();
    assert_eq!(
        run_cli(&site, Audience::Alarm, "Strážca", "B")
            .await
            .unwrap(),
        0
    );
    assert!(paths(&seen).is_empty());
    assert!(
        run_cli(&dir.path().join("missing.toml"), Audience::Alarm, "T", "B")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_unreadable_subscription_list_is_an_error() {
    let (dir, site) = cli_site(&[]);
    std::fs::write(dir.path().join("push_subscriptions.json"), "[oops").unwrap();
    assert!(
        run_cli(&site, Audience::Alarm, "T", "B").await.is_err(),
        "an unreadable list is not \"none\""
    );
    assert!(count_cli(&site).is_err());
}

/// A notice never creates the runtime secrets: the server makes them at
/// its start, and a JWT or VAPID key made here would stand in for
/// the band's.
#[tokio::test]
async fn a_notice_never_creates_the_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("iemmixer.toml");
    std::fs::write(&site, "port = 8080\n").unwrap();
    let secrets = dir.path().join(crate::secrets::SECRETS_DIR);
    // No subscription: nothing to send, nothing read or written.
    assert_eq!(run_cli(&site, Audience::Alarm, "T", "B").await.unwrap(), 0);
    assert!(!secrets.exists(), "no subscription: no secret made");
    assert!(
        !dir.path().join("push_subs_v2_migrated").exists(),
        "no marker made"
    );
    // A subscription but no VAPID key yet: an error, still nothing made.
    std::fs::write(dir.path().join("push_subs_v2_migrated"), b"").unwrap();
    std::fs::write(
        dir.path().join("push_subscriptions.json"),
        listed(&["https://push.example/1"]),
    )
    .unwrap();
    let err = run_cli(&site, Audience::Alarm, "T", "B").await.unwrap_err();
    assert!(err.to_string().contains("vapid"), "{err}");
    assert!(!secrets.exists(), "a missing key is not made by a notice");
}

#[test]
fn the_count_is_the_number_of_the_engineers_subscriptions() {
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("iemmixer.toml");
    std::fs::write(&site, "port = 8080\n").unwrap();
    assert_eq!(count_cli(&site).unwrap(), 0);
    let two = listed(&["https://push.example/1", "https://push.example/2"]);
    std::fs::write(dir.path().join("push_subscriptions.json"), &two).unwrap();
    assert_eq!(
        count_cli(&site).unwrap(),
        0,
        "no marker: the server's first start empties the list"
    );
    std::fs::write(dir.path().join("push_subs_v2_migrated"), b"").unwrap();
    assert_eq!(count_cli(&site).unwrap(), 2);
    assert!(count_cli(&dir.path().join("missing.toml")).is_err());
    assert!(
        !dir.path().join(crate::secrets::SECRETS_DIR).exists(),
        "counting writes nothing"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("push_subscriptions.json")).unwrap(),
        two
    );
}
