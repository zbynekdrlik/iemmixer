// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 iemmixer contributors.

//! The latency guard on the verdict (#122): its numbers and reasons, the
//! status lines it judges, the raw status read.

use super::*;

use latency::GuardRead;

/// The tests' bound on a socket wait.
#[cfg(target_os = "linux")]
const BOUND: std::time::Duration = std::time::Duration::from_secs(5);

/// One read health shows, none before it.
pub(super) fn shown(line: &str) -> latency::Reads<'_> {
    latency::Reads {
        shown: Some(line),
        before: None,
    }
}

/// The box's status line (the shape of `health::latency`'s tests): D 56, a
/// stage rack's flow at delay 16 on RX 1, a wireless one at 48 on RX 2, the
/// members' in-ear TX flow at 250 µs (24 samples).
pub(super) const STATUS: &str = r#"{"clock":{"ready":1,"holdover":0,"holdovers":2,"re_anchors":1,"freq_ppb":-750},"tx":[{"flow":1,"channels":2,"tx_channels":[1,2],"receiver_latency_us":250}],"rx":[{"flow":4,"channels":1,"rx_channels":[1],"delay":16},{"flow":5,"channels":1,"rx_channels":[2],"delay":48}],"engine":{"media":1,"offset":56,"blocks":1,"late":0,"missed":0,"rebootstraps":0,"max_process_us":80}}"#;

/// mic1 on RX 1 at 1 ms (its path 96), the wireless input on RX 2 at
/// `wireless` (its path 128).
pub(super) fn box_guard(wireless: u64) -> latency::Guard {
    latency::Guard {
        rate: 96_000,
        in_ear_tx: vec![1, 2],
        inputs: vec![
            latency::Input {
                rx: vec![1],
                budget: 96,
            },
            latency::Input {
                rx: vec![2],
                budget: wireless,
            },
        ],
    }
}

#[test]
fn every_path_at_its_budget_stays_healthy() {
    let v = judge(&engine_up(), &engine_reads(), &same())
        .with_latency(&GuardRead::Read(box_guard(128)), shown(STATUS));
    assert_eq!(judged(&v), (State::Healthy, vec![]));
    assert_eq!(
        v.latency.map(|l| (l.known, l.over, l.worst_samples)),
        Some((2, 0, Some(128)))
    );
    assert_eq!(v.state.exit_code(), 0);
}

#[test]
fn a_path_above_its_budget_degrades_a_healthy_box() {
    let v = judge(&engine_up(), &engine_reads(), &same())
        .with_latency(&GuardRead::Read(box_guard(127)), shown(STATUS));
    assert_eq!(
        judged(&v),
        (State::Degraded, vec![Reason::LatencyOverBudget])
    );
    assert_eq!(v.state.exit_code(), 1);
    // After the box's own reasons, never instead of them; a failed box stays failed.
    let v = judge(&engine_up(), &engine_reads(), &ServerAnswer::Silent)
        .with_latency(&GuardRead::Read(box_guard(127)), shown(STATUS));
    assert_eq!(
        judged(&v),
        (
            State::Failed,
            vec![Reason::ServerDown, Reason::LatencyOverBudget]
        )
    );
    let mut units = engine_up();
    units.engine.restarts = 1;
    let v = judge(&units, &engine_reads(), &same())
        .with_latency(&GuardRead::Read(box_guard(127)), shown(STATUS));
    assert_eq!(
        judged(&v),
        (
            State::Degraded,
            vec![Reason::Restarted, Reason::LatencyOverBudget]
        )
    );
}

#[test]
fn an_unread_in_ear_latency_or_guard_degrades_the_box() {
    let unread = STATUS.replace("\"receiver_latency_us\":250", "\"receiver_latency_us\":0");
    let v = judge(&engine_up(), &engine_reads(), &same())
        .with_latency(&GuardRead::Read(box_guard(128)), shown(&unread));
    assert_eq!(judged(&v), (State::Degraded, vec![Reason::LatencyUnread]));
    assert_eq!(v.latency.map(|l| l.unread_tx), Some(1));
    let v = judge(&engine_up(), &engine_reads(), &same())
        .with_latency(&GuardRead::Unreadable, shown(STATUS));
    assert_eq!(judged(&v), (State::Degraded, vec![Reason::LatencyUnread]));
}

#[test]
fn without_the_guard_s_file_nothing_is_judged() {
    let v = judge(&engine_up(), &engine_reads(), &same())
        .with_latency(&GuardRead::Absent, shown(STATUS));
    assert_eq!(judged(&v), (State::Healthy, vec![]));
    assert_eq!(v.latency, None);
}

#[test]
fn the_guard_judges_only_a_running_engine() {
    // The standalone device (no D) and a stopped stack: the numbers shown,
    // no reason; the device's own state kept.
    for (units, reads, state) in [
        (device_up(), device_reads(), State::Healthy),
        (stopped(), engine_reads(), State::Stopped),
    ] {
        for guard in [GuardRead::Read(box_guard(1)), GuardRead::Unreadable] {
            let v = judge(&units, &reads, &same()).with_latency(&guard, shown(STATUS));
            assert_eq!(judged(&v), (state, vec![]), "{units:?} {guard:?}");
            assert!(v.latency.is_some());
        }
    }
    // An engine that is not active (activating): its own unit_down, nothing more.
    let mut units = engine_up();
    units.engine.active = Active::Activating;
    let v = judge(&units, &engine_reads(), &same())
        .with_latency(&GuardRead::Read(box_guard(1)), shown(STATUS));
    assert!(
        !v.reasons.contains(&Reason::LatencyOverBudget),
        "{:?}",
        v.reasons
    );
}

#[test]
fn the_guard_judges_the_read_health_shows_with_the_one_before() {
    let good = r#"{"clock":{"ready":1,"holdover":0,"holdovers":0,"re_anchors":0,"freq_ppb":0}}"#;
    let other = r#"{"clock":{"ready":0,"holdover":0,"holdovers":0,"re_anchors":0,"freq_ppb":0}}"#;
    let pair = |shown, before| latency::Reads { shown, before };
    assert_eq!(
        reads(Some(good), Some(other)),
        pair(Some(other), Some(good))
    );
    assert_eq!(reads(Some(good), None), pair(Some(good), None));
    assert_eq!(reads(Some(good), Some("error: x")), pair(Some(good), None));
    assert_eq!(
        reads(Some("error: x"), Some(other)),
        pair(Some(other), None)
    );
    assert_eq!(reads(Some("error: x"), Some("{}")), pair(None, None));
    assert_eq!(reads(None, None), pair(None, None));
}

#[test]
fn an_in_ear_latency_unread_in_one_read_only_is_a_flow_just_started() {
    let unread = STATUS.replace("\"receiver_latency_us\":250", "\"receiver_latency_us\":0");
    let guard = GuardRead::Read(box_guard(128));
    let run = |shown: &str, before: Option<&str>| {
        judge(&engine_up(), &engine_reads(), &same()).with_latency(
            &guard,
            latency::Reads {
                shown: Some(shown),
                before,
            },
        )
    };
    // Unread now, read a second before (a receiver asked again) or the
    // other way round: no reason; the numbers stay the shown read's.
    let v = run(&unread, Some(STATUS));
    assert_eq!(judged(&v), (State::Healthy, vec![]));
    assert_eq!(v.latency.map(|l| l.unread_tx), Some(1));
    assert_eq!(
        judged(&run(STATUS, Some(&unread))),
        (State::Healthy, vec![])
    );
    // Unread in both, or with no read before that reads as flows: the reason.
    for before in [Some(unread.as_str()), None, Some("{\"rx\":7}")] {
        assert_eq!(
            judged(&run(&unread, before)),
            (State::Degraded, vec![Reason::LatencyUnread]),
            "{before:?}"
        );
    }
    // A path over its budget needs one read only.
    let over = GuardRead::Read(box_guard(127));
    let v = judge(&engine_up(), &engine_reads(), &same()).with_latency(
        &over,
        latency::Reads {
            shown: Some(STATUS),
            before: Some(&unread),
        },
    );
    assert_eq!(
        judged(&v),
        (State::Degraded, vec![Reason::LatencyOverBudget])
    );
}

#[test]
fn the_guard_s_line_is_numbers_and_fixed_words() {
    let guarded = judge(&engine_up(), &engine_reads(), &same())
        .with_latency(&GuardRead::Read(box_guard(127)), shown(STATUS));
    let unreadable = judge(&engine_up(), &engine_reads(), &same())
        .with_latency(&GuardRead::Unreadable, shown(STATUS));
    for v in [&guarded, &unreadable] {
        let parsed: serde_json::Value = serde_json::from_str(&v.line()).unwrap();
        let mut words = Vec::new();
        strings(&parsed, &mut words);
        for word in words {
            assert!(WORDS.contains(&word.as_str()), "{word:?} in {}", v.line());
        }
    }
    for reason in [Reason::LatencyOverBudget, Reason::LatencyUnread] {
        let word = serde_json::to_value(reason).unwrap();
        assert!(WORDS.contains(&word.as_str().unwrap()), "{word}");
    }
    // The guard's numbers, pinned once.
    assert!(
        guarded.line().ends_with(
            "\"server\":{\"answers\":1,\"build\":\"same\"},\"latency\":{\"inputs\":2,\
             \"known\":2,\"over\":1,\"unread_tx\":0,\"worst_samples\":128,\"budget_samples\":96}}}"
        ),
        "{}",
        guarded.line()
    );
    assert!(
        guarded
            .line()
            .contains("\"reasons\":[\"latency_over_budget\"],"),
        "{}",
        guarded.line()
    );
    assert!(
        unreadable.line().ends_with(
            "\"latency\":{\"inputs\":0,\"known\":0,\"over\":0,\"unread_tx\":0,\
             \"worst_samples\":null,\"budget_samples\":null}}}"
        ),
        "{}",
        unreadable.line()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn the_status_line_is_read_whole_from_the_control_socket() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    let dir = std::env::temp_dir().join(format!("iem-health-status-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("control.sock");
    let _ = std::fs::remove_file(&path);
    // No socket: no line.
    assert_eq!(status_line(&path), None);
    let listener = UnixListener::bind(&path).unwrap();
    let served = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(BOUND)).unwrap();
        let mut request = String::new();
        BufReader::new(&stream).read_line(&mut request).unwrap();
        (&stream).write_all(b"{\"rx\":[]}\nmore\n").unwrap();
        request
    });
    // dstack's read_status_line (v0.6.200): the first line, without its end.
    assert_eq!(status_line(&path).as_deref(), Some("{\"rx\":[]}"));
    assert_eq!(served.join().unwrap(), "status\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `STATUS` with the stage rack's flow of 4-sample packets played at
/// `playout` samples, whose packets the box wrote up to `write` µs after
/// they came in the last minute, the network at least `network` µs.
fn written(playout: u64, write: u64, network: u64) -> String {
    STATUS.replace(
        r#""rx_channels":[1],"delay":16"#,
        &format!(
            r#""rx_channels":[1],"delay":16,"fpp":4,"playout":{playout},"write_delay_max_us":{write},"network_latency_min_us":{network},"network_latency_p99_us":2000"#
        ),
    )
}

fn judge_line(line: &str) -> Verdict {
    judge(&engine_up(), &engine_reads(), &same())
        .with_latency(&GuardRead::Read(box_guard(128)), shown(line))
}

/// #167: for six days the box wrote the stage rack's packets later than it
/// played them, and health read healthy while samples were lost.
#[test]
fn a_box_that_writes_a_flow_later_than_it_plays_is_degraded() {
    let v = judge_line(&written(40, 502, 60));
    assert_eq!(v.state, State::Degraded);
    assert!(
        v.line().contains(r#""reasons":["rx_behind"]"#),
        "{}",
        v.line()
    );
    assert_eq!(v.state.exit_code(), 1);
    // The last µs in time (44 samples: 458 µs) and the first late.
    let healthy = (State::Healthy, vec![]);
    assert_eq!(judged(&judge_line(&written(40, 398, 60))), healthy);
    assert_eq!(judge_line(&written(40, 399, 60)).state, State::Degraded);
    // A flow without the numbers (just granted, another dstack) says nothing.
    assert_eq!(judged(&judge_line(STATUS)), healthy);
}

/// A network or sender later than the playout by itself is not the box: in
/// `written` 1 % of the packets come 2 ms late throughout.
#[test]
fn a_late_network_alone_is_not_the_box_behind() {
    let healthy = (State::Healthy, vec![]);
    assert_eq!(judged(&judge_line(&written(40, 80, 60))), healthy);
    assert_eq!(judged(&judge_line(&written(40, 1, 459))), healthy);
}

/// A slot whose flow ended keeps its last numbers, with a playout of 0 and
/// no channels.
#[test]
fn an_ended_flow_is_not_behind() {
    let healthy = (State::Healthy, vec![]);
    assert_eq!(judged(&judge_line(&written(0, 502, 10))), healthy);
    let unnamed = written(40, 502, 60).replace(r#""rx_channels":[1],"#, "");
    assert_eq!(judged(&judge_line(&unnamed)), healthy);
}

/// `STATUS` with the stage rack's flow (4-sample packets, from `source`)
/// that has had `packets` packets and `gap_frames` samples missing.
fn counted(source: &str, packets: u64, gap_frames: u64) -> String {
    STATUS.replace(
        r#""rx_channels":[1],"delay":16"#,
        &format!(
            r#""source":"{source}","rx_channels":[1],"delay":16,"fpp":4,"packets":{packets},"gap_frames":{gap_frames}"#
        ),
    )
}

fn judge_two(before: &str, now: &str) -> Verdict {
    judge(&engine_up(), &engine_reads(), &same()).with_latency(
        &GuardRead::Read(box_guard(128)),
        latency::Reads {
            shown: Some(now),
            before: Some(before),
        },
    )
}

/// #195: the rack skipped 15 % of one flow's packets for 48 minutes, and
/// health read healthy.
#[test]
fn a_flow_that_loses_its_packets_is_degraded() {
    let before = counted("a:1", 1_000_000, 40_000);
    let v = judge_two(&before, &counted("a:1", 1_020_350, 54_600));
    assert_eq!(v.state, State::Degraded);
    assert!(
        v.line().contains(r#""reasons":["rx_losing"]"#),
        "{}",
        v.line()
    );
    // One of a hundred packets is the first that counts, one of 101 is not.
    let of = |packets: u64| judge_two(&before, &counted("a:1", 1_000_000 + packets, 40_004)).state;
    assert_eq!(of(99), State::Degraded);
    assert_eq!(of(100), State::Healthy);
    // A flow that brings nothing but gaps.
    assert_eq!(of(0), State::Degraded);
}

/// What was lost before the first read is over, and an engine started anew
/// or another transmitter in the slot has no count to compare with.
#[test]
fn an_earlier_loss_and_new_counts_are_not_losing() {
    let healthy = (State::Healthy, vec![]);
    let before = counted("a:1", 1_000_000, 40_000);
    for now in [
        before.clone(),
        counted("a:1", 1_024_000, 40_000),
        counted("a:1", 24_000, 4_000),
        counted("a:2", 1_024_000, 80_000),
        counted("a:1", 1_024_000, 80_000).replace(r#""flow":4"#, r#""flow":6"#),
        counted("a:1", 1_020_000, 56_000).replace(r#""fpp":4"#, r#""fpp":0"#),
        STATUS.to_string(),
    ] {
        assert_eq!(judged(&judge_two(&before, &now)), healthy, "{now}");
    }
    assert_eq!(judged(&judge_two(STATUS, &before)), healthy);
}
