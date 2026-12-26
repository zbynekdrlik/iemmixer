//! The client's own engineer pass (#10 decision, 2026-10-07): with
//! `--jwt-secret-file` the client reads the server's JWT secret, makes the
//! engineer's pass itself and never logs in. The build check still comes
//! first; an unreadable secret sends nothing at all. The fake takes a pass
//! only when it is made with the script's secret, as the server does.
//! `iem-soakclient token` makes the live run's passes with the same secret: the binary's own test is
//! here, its decisions are `mint.rs`'s.

use std::path::Path;

use iem_soakclient::PASS_MARGIN;

use super::*;

/// `content` written as the server writes its `jwt_secret`, one line, in a
/// new temporary directory (kept alive by the caller).
fn secret_file(content: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jwt_secret");
    std::fs::write(&path, format!("{content}\n")).unwrap();
    (dir, path)
}

fn with_secret() -> Fake {
    Fake::start(Script {
        secret: Some(SECRET),
        ..Script::default()
    })
}

#[test]
fn with_the_secret_file_the_client_makes_its_own_pass_and_never_logs_in() {
    let fake = with_secret();
    let (_dir, file) = secret_file(SECRET);
    let ran = run_as(
        args(&fake.origin(), true, 1),
        Credential::SecretFile(file),
        Duration::from_secs(6),
        None,
    );
    assert!(ran.summary.complete, "{:?}", ran.summary);
    // The build check first, then the sockets: no login.
    let seen = fake.seen();
    assert_eq!(seen.first().map(String::as_str), Some("/api/version"));
    assert_eq!(times(&seen, "/api/login"), 0, "{seen:?}");
    // Both sockets, once each, with one pass: the engineer's, made with the
    // secret, valid for the run's second and the margin.
    let mut cookies: Vec<String> = fake.cookies.try_iter().collect();
    cookies.sort_unstable();
    let [listen, mixer] = &cookies[..] else {
        panic!("one mixer and one listen socket: {seen:?}");
    };
    let value = mixer.strip_prefix("mixer ").unwrap();
    assert_eq!(listen.strip_prefix("listen "), Some(value));
    let (name, left) = pass_of(value, SECRET).expect("the server takes it");
    assert_eq!(name, "engineer");
    assert!(
        (PASS_MARGIN - 20..=1 + PASS_MARGIN).contains(&left),
        "{left}"
    );
    assert_eq!(fake.heard(), [format!("listen {STOP}")]);
}

#[test]
fn the_build_check_comes_first_with_the_secret_file_too() {
    // The LAN URL names another build: the client goes nowhere, and the
    // pass is never shown to it.
    let b = Fake::start(Script {
        version: Some("fedcba9"),
        secret: Some(SECRET),
        ..Script::default()
    });
    let a = Fake::start(Script {
        lan_url: Some(format!("{}/", b.origin())),
        ..Script::default()
    });
    let (_dir, file) = secret_file(SECRET);
    let ran = run_as(
        args(&a.origin(), false, 30),
        Credential::SecretFile(file),
        Duration::from_secs(5),
        None,
    );
    assert_eq!(ran.summary.error, Some(Reason::WrongServer));
    assert_eq!(a.seen(), ["/api/site"]);
    assert_eq!(b.seen(), ["/api/version"]);
}

#[test]
fn a_pass_made_with_another_secret_is_refused_at_the_sockets() {
    // The fake really checks the signature: a pass from another secret
    // opens no socket, and the run ends `server-gone` without a login.
    let fake = with_secret();
    let (_dir, file) = secret_file("another-synthetic-secret");
    let ran = run_as(
        args(&fake.origin(), true, 30),
        Credential::SecretFile(file),
        Duration::from_secs(5),
        None,
    );
    assert_eq!(ran.summary.error, Some(Reason::ServerGone));
    assert_eq!(times(&fake.seen(), "/api/login"), 0);
}

#[test]
fn an_unreadable_secret_file_ends_the_run_before_any_request() {
    let (dir, blank) = secret_file("");
    for file in [dir.path().join("missing"), blank] {
        let fake = with_secret();
        // Not --direct: not even /api/site is read.
        let ran = run_as(
            args(&fake.origin(), false, 30),
            Credential::SecretFile(file.clone()),
            Duration::from_secs(5),
            None,
        );
        assert_eq!(
            ran.summary.error,
            Some(Reason::SecretUnreadable),
            "{file:?}"
        );
        assert!(!ran.summary.complete);
        let written: Vec<&Summary> = ran.written.iter().map(|(_, s)| s).collect();
        assert_eq!(written, [&ran.summary], "one summary, the end's");
        assert!(fake.seen().is_empty(), "{file:?}");
    }
}

#[test]
fn the_binary_takes_the_secret_file_or_the_pin_never_both_nor_neither() {
    let fake = with_secret();
    let (dir, file) = secret_file(SECRET);
    let out = dir.path().join("soakclient.json");
    let argv = |file: Option<&Path>, seconds: &str| -> Vec<String> {
        let origin = fake.origin();
        let mut argv = [
            "--base",
            origin.as_str(),
            "--direct",
            "--member",
            "member9",
            "--expect-build",
            BUILD,
            "--seconds",
            seconds,
            "--out",
            out.to_str().unwrap(),
        ]
        .map(str::to_owned)
        .to_vec();
        if let Some(file) = file {
            argv.extend([
                "--jwt-secret-file".to_owned(),
                file.to_str().unwrap().to_owned(),
            ]);
        }
        argv
    };
    let path = file.to_str().unwrap();
    // Both, and neither: 2 before any request; the error line names neither
    // the PIN nor the path.
    let both = exe(argv(Some(&file), "30"), Some(PIN));
    let neither = exe(argv(None, "30"), None);
    let first = |o: &Output| {
        String::from_utf8_lossy(&o.stderr)
            .lines()
            .next()
            .map(str::to_owned)
    };
    for refused in [&both, &neither] {
        assert_eq!(refused.status.code(), Some(2));
        let line = first(refused).unwrap();
        assert!(!line.contains(PIN) && !line.contains(path), "{line}");
    }
    assert_ne!(first(&both), first(&neither));
    assert!(fake.seen().is_empty());
    // The secret file alone: a whole run, 0, no login.
    let done = exe(argv(Some(&file), "1"), None);
    let stderr = String::from_utf8_lossy(&done.stderr);
    assert_eq!(done.status.code(), Some(0), "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(
        serde_json::from_slice::<Summary>(&done.stdout)
            .unwrap()
            .complete
    );
    assert_eq!(times(&fake.seen(), "/api/login"), 0);
    // A missing secret file: 1, the code alone on stderr, its summary in the
    // file and on stdout, nothing requested, neither the path nor a secret
    // printed.
    let missing = dir.path().join("missing");
    let unread = exe(argv(Some(&missing), "30"), None);
    assert_eq!(unread.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&unread.stderr);
    assert_eq!(stderr.trim(), "iem-soakclient: secret-unreadable");
    let stdout = String::from_utf8_lossy(&unread.stdout);
    let summary: Summary = serde_json::from_str(&stdout).unwrap();
    assert_eq!(summary.error, Some(Reason::SecretUnreadable));
    let file_summary: Summary = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!(file_summary, summary);
    for shown in [&stdout, &stderr] {
        assert!(
            !shown.contains("missing") && !shown.contains(SECRET),
            "{shown}"
        );
    }
    assert!(fake.seen().is_empty());
}

/// `iem-soakclient token` with `argv` after the subcommand (no PIN in its
/// environment).
fn mint(argv: &[&str]) -> Output {
    let mut all = vec!["token".to_owned()];
    all.extend(argv.iter().map(|a| (*a).to_owned()));
    exe(all, None)
}

#[test]
fn the_token_subcommand_writes_the_pass_to_its_file_and_prints_only_a_fixed_word() {
    let (dir, file) = secret_file(SECRET);
    let secret = file.to_str().unwrap();
    let out = |name: &str| dir.path().join(name);
    let member_out = out("member.token");
    let engineer_out = out("engineer.token");
    let member = mint(&[
        "--jwt-secret-file",
        secret,
        "--sub",
        "member9",
        "--seconds",
        "3600",
        "--out",
        member_out.to_str().unwrap(),
    ]);
    let engineer = mint(&[
        "--jwt-secret-file",
        secret,
        "--sub",
        "engineer",
        "--engineer",
        "--seconds",
        "60",
        "--out",
        engineer_out.to_str().unwrap(),
    ]);
    for (done, path, sub, seconds) in [
        (&member, &member_out, "member9", 3_600),
        (&engineer, &engineer_out, "engineer", 60),
    ] {
        let stdout = String::from_utf8_lossy(&done.stdout);
        let stderr = String::from_utf8_lossy(&done.stderr);
        assert_eq!(done.status.code(), Some(0), "{stderr}");
        assert!(stderr.is_empty(), "{stderr}");
        assert_eq!(stdout, "token-written\n");
        // The file holds the pass alone; the server takes it as `sub`'s.
        let pass = std::fs::read_to_string(path).unwrap();
        let (name, left) = pass_of(&pass, SECRET).expect("the server takes it");
        assert_eq!(name, sub);
        assert!((seconds - 20..=seconds).contains(&left), "{left}");
        for part in pass.split('.').skip(1) {
            assert!(!stdout.contains(part) && !stderr.contains(part));
        }
    }
    // A member with --engineer: 2, nothing written, no value printed.
    let refused_out = out("refused.token");
    let refused = mint(&[
        "--jwt-secret-file",
        secret,
        "--sub",
        "member9",
        "--engineer",
        "--seconds",
        "60",
        "--out",
        refused_out.to_str().unwrap(),
    ]);
    assert_eq!(refused.status.code(), Some(2));
    assert!(refused.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.starts_with("iem-soakclient token: "), "{stderr}");
    for value in ["member9", secret, refused_out.to_str().unwrap()] {
        assert!(!stderr.contains(value), "{stderr}");
    }
    assert!(!refused_out.exists());
    // A missing secret: 1, the code alone, no file. An existing file: 1,
    // the code alone, the file as it was.
    let missing = dir.path().join("missing");
    let unread_out = out("unread.token");
    let unread = mint(&[
        "--jwt-secret-file",
        missing.to_str().unwrap(),
        "--sub",
        "member9",
        "--seconds",
        "60",
        "--out",
        unread_out.to_str().unwrap(),
    ]);
    let before = std::fs::read(&member_out).unwrap();
    let again = mint(&[
        "--jwt-secret-file",
        secret,
        "--sub",
        "member9",
        "--seconds",
        "60",
        "--out",
        member_out.to_str().unwrap(),
    ]);
    for (failed, code) in [(&unread, "secret-unreadable"), (&again, "token-unwritable")] {
        assert_eq!(failed.status.code(), Some(1));
        assert!(failed.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert_eq!(stderr.trim_end(), format!("iem-soakclient: {code}"));
    }
    assert!(!unread_out.exists());
    assert_eq!(std::fs::read(&member_out).unwrap(), before);
}
