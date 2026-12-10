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

/// Two taps within this reset a fader-like control.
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
    /// Whether the page is shown without a login.
    pub fn is_public(self) -> bool {
        matches!(self, Self::Landing | Self::Login)
    }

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

/// What makes a press on a control a use of it (its `data-gesture`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    /// `press`: any press (Talk).
    Press,
    /// `hold`: a press held until the control took it.
    Hold,
    /// `double-tap`: a held press, or a double tap, which resets it.
    DoubleTap,
}

impl Gesture {
    /// The gesture an element's `data-gesture` names.
    pub fn of(attribute: &str) -> Option<Self> {
        match attribute {
            "press" => Some(Self::Press),
            "hold" => Some(Self::Hold),
            "double-tap" => Some(Self::DoubleTap),
            _ => None,
        }
    }
}

struct Press {
    pointer: i32,
    control: String,
    gesture: Gesture,
    since_ms: f64,
}

/// The fingers (and the mouse) down on gesture controls: which releases are
/// a use. Each pointer has its own press, so Talk held with one finger and a
/// fader moved with another are two uses.
#[derive(Default)]
pub struct Presses {
    down: Vec<Press>,
    tap: Option<(String, f64)>,
}

impl Presses {
    /// `pointer` went down on `control`.
    pub fn pressed(&mut self, pointer: i32, control: String, gesture: Gesture, now_ms: f64) {
        self.down.retain(|p| p.pointer != pointer);
        self.down.push(Press {
            pointer,
            control,
            gesture,
            since_ms: now_ms,
        });
    }

    fn take(&mut self, pointer: i32) -> Option<Press> {
        let at = self.down.iter().position(|p| p.pointer == pointer)?;
        Some(self.down.swap_remove(at))
    }

    /// The browser took `pointer` over (the finger scrolls the page).
    pub fn cancelled(&mut self, pointer: i32) {
        if self.take(pointer).is_some() {
            self.tap = None;
        }
    }

    /// `pointer` went up, wherever it is now; `taken` says whether its
    /// control had taken the press (it shows itself active). Returns the
    /// control if that was a use.
    pub fn released(&mut self, pointer: i32, taken: bool) -> Option<String> {
        let press = self.take(pointer)?;
        let last_tap = self.tap.take();
        if taken || press.gesture == Gesture::Press {
            return Some(press.control);
        }
        if press.gesture == Gesture::DoubleTap {
            if last_tap.is_some_and(|(control, at)| {
                control == press.control && press.since_ms - at < DOUBLE_TAP_MS
            }) {
                return Some(press.control);
            }
            self.tap = Some((press.control, press.since_ms));
        }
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
        assert!(UsagePage::Landing.is_public() && UsagePage::Login.is_public());
        assert!(!UsagePage::Engineer.is_public() && !UsagePage::Member.is_public());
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

    /// A press and release of pointer 1 that the control did not take.
    fn tap(p: &mut Presses, control: &str, gesture: Gesture, at_ms: f64) -> Option<String> {
        p.pressed(1, control.into(), gesture, at_ms);
        p.released(1, false)
    }

    #[test]
    fn a_press_the_control_took_is_one_use() {
        let mut p = Presses::default();
        p.pressed(1, "eq-freq".into(), Gesture::Hold, 1000.0);
        assert_eq!(p.released(1, true), Some("eq-freq".into()));
        assert_eq!(p.released(1, true), None, "one press, one use");
        assert_eq!(tap(&mut p, "eq-freq", Gesture::Hold, 2000.0), None);
        assert_eq!(tap(&mut p, "eq-freq", Gesture::Hold, 2100.0), None);
    }

    #[test]
    fn talk_counts_every_press() {
        let mut p = Presses::default();
        assert_eq!(
            tap(&mut p, "talk", Gesture::Press, 1000.0),
            Some("talk".into())
        );
    }

    #[test]
    fn a_double_tap_on_one_control_is_one_use() {
        let mut p = Presses::default();
        let t = Gesture::DoubleTap;
        assert_eq!(tap(&mut p, "pan", t, 1000.0), None);
        assert_eq!(tap(&mut p, "pan", t, 1499.0), Some("pan".into()));
        assert_eq!(tap(&mut p, "pan", t, 1600.0), None, "the third starts anew");
        assert_eq!(tap(&mut p, "pan", t, 2100.0), None, "too late");
        assert_eq!(tap(&mut p, "level", t, 2200.0), None, "another control");
    }

    #[test]
    fn two_fingers_are_two_uses() {
        let mut p = Presses::default();
        p.pressed(1, "talk".into(), Gesture::Press, 1000.0);
        p.pressed(2, "channel-level".into(), Gesture::DoubleTap, 1100.0);
        p.pressed(3, "channel-level".into(), Gesture::DoubleTap, 1200.0);
        p.cancelled(3);
        assert_eq!(p.released(9, true), None, "a finger on no control");
        assert_eq!(p.released(2, true), Some("channel-level".into()));
        assert_eq!(p.released(1, false), Some("talk".into()));
    }

    #[test]
    fn a_press_the_browser_took_over_is_no_use() {
        let mut p = Presses::default();
        let t = Gesture::DoubleTap;
        p.pressed(1, "level".into(), t, 1000.0);
        p.cancelled(1);
        assert_eq!(p.released(1, true), None);
        // Nor does a tap before a scroll count towards a double tap.
        assert_eq!(tap(&mut p, "level", t, 3000.0), None);
        p.pressed(1, "level".into(), t, 3100.0);
        p.cancelled(1);
        assert_eq!(tap(&mut p, "level", t, 3200.0), None);
    }

    #[test]
    fn gestures_are_read_from_their_attribute() {
        assert_eq!(Gesture::of("press"), Some(Gesture::Press));
        assert_eq!(Gesture::of("hold"), Some(Gesture::Hold));
        assert_eq!(Gesture::of("double-tap"), Some(Gesture::DoubleTap));
        assert_eq!(Gesture::of(""), None);
    }
}
