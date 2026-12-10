//! The UI's usage log (#150): which control of which page is used, how often
//! and when, so a control is kept, moved or removed from data. The page
//! records (`iem-ui` `usage`), the server stores and sums up (`iem-server`
//! `ui_usage`). The rules both sides share are here.
//!
//! No person is in it: a page is its route, never a member's id, and every
//! digit of a PIN pad is the same control.

use serde::{Deserialize, Serialize};

/// Where a page posts its events (`POST`) and the engineer reads the summary
/// (`GET`).
pub const PATH: &str = "/api/ui-usage";

/// Most events in one post.
pub const MAX_BATCH: usize = 100;

/// Longest control id.
pub const MAX_CONTROL: usize = 48;

/// The oldest an event may be when it arrives: a page posts every few
/// seconds and when it is hidden.
pub const MAX_AGE_MS: u64 = 3_600_000;

/// A press shorter than this moves no fader, pan, EQ or limiter control
/// (their activation delay), so it is no use of one.
pub const HOLD_MS: f64 = 150.0;

/// Two taps within this reset such a control.
pub const DOUBLE_TAP_MS: f64 = 500.0;

/// A page by its route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum UsagePage {
    #[serde(rename = "/")]
    Landing,
    #[serde(rename = "/login")]
    Login,
    #[serde(rename = "/engineer")]
    Engineer,
    #[serde(rename = "/:member")]
    Member,
}

impl UsagePage {
    /// The page at `path`, without whose page it is.
    pub fn of(path: &str) -> Self {
        match path.trim_matches('/') {
            "" => Self::Landing,
            "login" => Self::Login,
            "engineer" => Self::Engineer,
            _ => Self::Member,
        }
    }
}

/// What was done with the control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageKind {
    Click,
    Change,
    /// A fader-like control held, dragged or double-tapped, or Talk held.
    Gesture,
}

/// One use, as the page sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageEvent {
    /// How long ago it was when the page sent it. An age, not a time: a
    /// phone's clock may be wrong.
    pub age_ms: u64,
    pub page: UsagePage,
    pub control: String,
    pub kind: UsageKind,
}

/// One control's use over the days asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRow {
    pub page: UsagePage,
    pub control: String,
    pub kind: UsageKind,
    pub count: u64,
    /// Days (the box's calendar) with at least one use.
    pub days: u64,
    /// Unix milliseconds.
    pub first_ms: i64,
    pub last_ms: i64,
}

/// Whether `id` is a control id: lowercase words joined by dashes.
pub fn is_control_id(id: &str) -> bool {
    id.len() <= MAX_CONTROL
        && id.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// The presses on fader-like controls: which releases are a use.
#[derive(Debug, Default)]
pub struct Presses {
    down: Option<(String, f64)>,
    tap: Option<(String, f64)>,
}

impl Presses {
    /// A pointer went down on `control` at `now_ms`.
    pub fn pressed(&mut self, control: String, now_ms: f64) {
        self.down = Some((control, now_ms));
    }

    /// The browser took the pointer over (the finger scrolls the page).
    pub fn cancelled(&mut self) {
        self.down = None;
        self.tap = None;
    }

    /// The pointer went up, wherever it is now: the control used, if the
    /// press was held or was the second tap.
    pub fn released(&mut self, now_ms: f64) -> Option<String> {
        let (control, since) = self.down.take()?;
        let last_tap = self.tap.take();
        if now_ms - since >= HOLD_MS {
            return Some(control);
        }
        if last_tap.is_some_and(|(c, at)| c == control && since - at < DOUBLE_TAP_MS) {
            return Some(control);
        }
        self.tap = Some((control, since));
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_its_route_and_never_names_a_person() {
        assert_eq!(UsagePage::of("/"), UsagePage::Landing);
        assert_eq!(UsagePage::of("/login"), UsagePage::Login);
        assert_eq!(UsagePage::of("/engineer/"), UsagePage::Engineer);
        assert_eq!(UsagePage::of("/member3"), UsagePage::Member);
        assert_eq!(
            serde_json::to_string(&UsagePage::of("/member3")).unwrap(),
            r#""/:member""#
        );
    }

    #[test]
    fn control_ids_are_lowercase_words_joined_by_dashes() {
        for good in ["mute", "eq-band-2", &"a".repeat(MAX_CONTROL)] {
            assert!(is_control_id(good), "{good}");
        }
        for bad in [
            "",
            "-",
            "a-",
            "a--b",
            "Mute",
            "a b",
            "a\nb",
            "č",
            &"a".repeat(MAX_CONTROL + 1),
        ] {
            assert!(!is_control_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_held_press_is_a_use_and_a_short_one_is_not() {
        let mut p = Presses::default();
        p.pressed("level".into(), 1000.0);
        assert_eq!(p.released(1149.0), None);
        p.pressed("level".into(), 5000.0);
        assert_eq!(p.released(5150.0), Some("level".into()));
        assert_eq!(p.released(5200.0), None, "one press, one use");
    }

    #[test]
    fn a_double_tap_on_one_control_is_one_use() {
        let mut p = Presses::default();
        p.pressed("pan".into(), 1000.0);
        assert_eq!(p.released(1050.0), None);
        p.pressed("pan".into(), 1499.0);
        assert_eq!(p.released(1520.0), Some("pan".into()));
        // The third tap starts anew.
        p.pressed("pan".into(), 1600.0);
        assert_eq!(p.released(1620.0), None);
        // Too late, or on another control.
        p.pressed("pan".into(), 2100.0);
        assert_eq!(p.released(2120.0), None);
        p.pressed("level".into(), 2200.0);
        assert_eq!(p.released(2220.0), None);
    }

    #[test]
    fn a_press_the_browser_took_over_is_no_use() {
        let mut p = Presses::default();
        p.pressed("level".into(), 1000.0);
        p.cancelled();
        assert_eq!(p.released(2000.0), None);
        // Nor does a tap before a scroll count towards a double tap.
        p.pressed("level".into(), 3000.0);
        assert_eq!(p.released(3010.0), None);
        p.cancelled();
        p.pressed("level".into(), 3100.0);
        assert_eq!(p.released(3110.0), None);
    }
}
