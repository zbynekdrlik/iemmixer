//! The finger that holds a control, and no other (#190).
//!
//! A browser tells a control in `TouchEvent::touches` about every finger on
//! the glass, in the order they came down. Reading the first of them moved a
//! fader by somebody else's finger, and made it jump by the way between two
//! fingers when the first one was lifted.
//!
//! The hold of 150 ms and what a drag does stay with the control.

use leptos::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, EventTarget, PointerEvent, TouchEvent, TouchList};

/// A move that goes this much further (px) down or up than aside scrolls the page.
const SCROLLS_PX: f64 = 10.0;
/// A finger that strayed this far (px) from where it came down did not tap.
const STRAYED_PX: f64 = 30.0;
/// A finger rolls by so little (px) while it taps; a drag goes further.
const TREMBLE_PX: f64 = 4.0;
/// Two events so close in time (ms) tell of the same finger: no browser gives
/// its number to another one that fast.
const SAME_MOMENT_MS: f64 = 20.0;

/// How close in time and place two taps are a double tap.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DoubleTap {
    pub within_ms: f64,
    pub within_px: f64,
}

/// A finger came down on the control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Press {
    /// Another one holds it.
    Second,
    Taken,
    Double,
}

/// A finger on the control moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Move {
    /// Not the one that holds it.
    Other,
    /// Not held for long enough yet.
    Early,
    Scroll,
    /// How far aside (px): since the last move, and since the control was taken.
    Drag {
        by: f64,
        all: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Finger {
    id: i32,
    x: f64,
    y: f64,
}

/// The control that `target` is a part of.
fn control(target: Option<EventTarget>) -> Option<Element> {
    let element: Element = target?.dyn_into().ok()?;
    element.closest("[data-control]").ok()?
}

/// Those of `list` that came down on the control of `ev`. Also
/// `changedTouches` has the ones on other controls: two that come down in
/// one moment are told to both.
fn fingers(ev: &TouchEvent, list: &TouchList) -> Vec<Finger> {
    let own = control(ev.target());
    (0..list.length())
        .filter_map(|i| list.get(i))
        .filter(|touch| control(touch.target()) == own)
        .map(|touch| Finger {
            id: touch.identifier(),
            x: f64::from(touch.client_x()),
            y: f64::from(touch.client_y()),
        })
        .collect()
}

fn pointer(ev: &PointerEvent) -> Finger {
    Finger {
        id: ev.pointer_id(),
        x: f64::from(ev.client_x()),
        y: f64::from(ev.client_y()),
    }
}

fn find(fingers: &[Finger], id: i32) -> Option<Finger> {
    fingers.iter().copied().find(|finger| finger.id == id)
}

#[derive(Debug)]
struct Held {
    from: Finger,
    /// When it came down.
    at: f64,
    /// Where it was when the control was taken, and at the last move.
    base_x: f64,
    last_x: f64,
}

#[derive(Debug, Default)]
struct State {
    held: Option<Held>,
    /// When and where the last tap came down.
    tap: Option<(f64, f64)>,
}

impl State {
    /// `down` came down on the control just now, `glass` are all that are on it.
    fn press(
        &mut self,
        down: &[Finger],
        glass: &[Finger],
        now: f64,
        double: Option<DoubleTap>,
    ) -> Press {
        let Some(&new) = down.first() else {
            return Press::Second;
        };
        // One that is no longer on the glass is gone, even if its end was never
        // told; one that comes down again was gone. But the parts of a control
        // may each tell of the fingers that came down in one moment.
        let is_held = self.held.as_ref().is_some_and(|held| {
            if find(down, held.from.id).is_some() {
                (now - held.at).abs() < SAME_MOMENT_MS
            } else {
                find(glass, held.from.id).is_some()
            }
        });
        if is_held {
            return Press::Second;
        }
        self.held = Some(Held {
            from: new,
            at: now,
            base_x: new.x,
            last_x: new.x,
        });
        let is_double = self.tap.zip(double).is_some_and(|((at, x), double)| {
            now - at < double.within_ms && (new.x - x).abs() < double.within_px
        });
        self.tap = (!is_double).then_some((now, new.x));
        if is_double {
            Press::Double
        } else {
            Press::Taken
        }
    }

    /// A pointer tells of itself alone, and whether it `is_first`: the only
    /// one of its kind. Then the one that held the control is gone.
    fn pointer_press(
        &mut self,
        new: Finger,
        is_first: bool,
        now: f64,
        double: Option<DoubleTap>,
    ) -> Press {
        let held = self.held.as_ref().filter(|_| !is_first);
        let glass: Vec<Finger> = held
            .map(|held| held.from)
            .into_iter()
            .chain([new])
            .collect();
        self.press(&[new], &glass, now, double)
    }

    fn pointer_ended(&mut self, gone: Finger, taken: bool) -> bool {
        let glass: Vec<Finger> = self
            .held
            .as_ref()
            .map(|held| held.from)
            .into_iter()
            .collect();
        self.ended(&[gone], &glass, taken)
    }

    fn moved(&mut self, glass: &[Finger], is_active: bool) -> Move {
        let Some(held) = &mut self.held else {
            return Move::Other;
        };
        let Some(now) = find(glass, held.from.id) else {
            return Move::Other;
        };
        let aside = (now.x - held.from.x).abs();
        let along = (now.y - held.from.y).abs();
        let scrolls = !is_active && along > aside + SCROLLS_PX;
        if scrolls || aside.max(along) > STRAYED_PX {
            self.tap = None;
        }
        let by = now.x - held.last_x;
        held.last_x = now.x;
        if scrolls {
            held.base_x = now.x;
            Move::Scroll
        } else if is_active {
            // A drag: whoever takes the control again at once goes on with it.
            let all = now.x - held.base_x;
            if all.abs() > TREMBLE_PX {
                self.tap = None;
            }
            Move::Drag { by, all }
        } else {
            held.base_x = now.x;
            Move::Early
        }
    }

    /// Fingers were lifted (`gone`), or `taken` by the browser for a gesture
    /// of its own: whether the one that holds the control was among them.
    fn ended(&mut self, gone: &[Finger], glass: &[Finger], taken: bool) -> bool {
        let is_over = self.held.as_ref().is_some_and(|held| {
            find(gone, held.from.id).is_some() || find(glass, held.from.id).is_none()
        });
        if is_over {
            self.held = None;
            if taken {
                self.tap = None;
            }
        }
        is_over
    }
}

/// The finger on one control.
#[derive(Clone, Copy)]
pub(crate) struct Grip(StoredValue<State, LocalStorage>);

impl Grip {
    pub fn new() -> Self {
        Self(StoredValue::new_local(State::default()))
    }

    /// `touchstart`. Without `double` two taps are two taps.
    pub fn press(self, ev: &TouchEvent, now: f64, double: Option<DoubleTap>) -> Press {
        let down = fingers(ev, &ev.changed_touches());
        let glass = fingers(ev, &ev.touches());
        self.0
            .try_update_value(|state| state.press(&down, &glass, now, double))
            .unwrap_or(Press::Second)
    }

    /// `touchmove`, of a control that is held for long enough (`is_active`) or not yet.
    pub fn moved(self, ev: &TouchEvent, is_active: bool) -> Move {
        let glass = fingers(ev, &ev.touches());
        self.0
            .try_update_value(|state| state.moved(&glass, is_active))
            .unwrap_or(Move::Other)
    }

    /// `touchend` and `touchcancel`: whether the control was let go.
    pub fn ended(self, ev: &TouchEvent) -> bool {
        let gone = fingers(ev, &ev.changed_touches());
        let glass = fingers(ev, &ev.touches());
        let taken = ev.type_() == "touchcancel";
        self.0
            .try_update_value(|state| state.ended(&gone, &glass, taken))
            .unwrap_or(false)
    }

    /// `pointerdown`, for a control that hears of pointers instead of touches.
    pub fn pointer_press(self, ev: &PointerEvent, now: f64, double: Option<DoubleTap>) -> Press {
        let (new, is_first) = (pointer(ev), ev.is_primary());
        self.0
            .try_update_value(|state| state.pointer_press(new, is_first, now, double))
            .unwrap_or(Press::Second)
    }

    /// `pointermove`
    pub fn pointer_moved(self, ev: &PointerEvent, is_active: bool) -> Move {
        self.0
            .try_update_value(|state| state.moved(&[pointer(ev)], is_active))
            .unwrap_or(Move::Other)
    }

    /// `pointerup` and `pointercancel`: whether the control was let go.
    pub fn pointer_ended(self, ev: &PointerEvent) -> bool {
        let taken = ev.type_() == "pointercancel";
        self.0
            .try_update_value(|state| state.pointer_ended(pointer(ev), taken))
            .unwrap_or(false)
    }
}

/// Keeps the browser from its own use of this touch (a scroll, a zoom, a
/// click), when it still can be kept: a scroll that is on its way cannot, and
/// Chrome logs each try.
pub fn keep_from_browser(ev: &TouchEvent) {
    if ev.cancelable() {
        ev.prevent_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOUBLE: Option<DoubleTap> = Some(DoubleTap {
        within_ms: 500.0,
        within_px: 30.0,
    });

    fn finger(id: i32, x: f64, y: f64) -> Finger {
        Finger { id, x, y }
    }

    /// A control that the finger 1 has just taken at (100, 50).
    fn taken() -> State {
        let mut state = State::default();
        let first = [finger(1, 100.0, 50.0)];
        assert_eq!(state.press(&first, &first, 1_000.0, DOUBLE), Press::Taken);
        state
    }

    #[test]
    fn a_drag_starts_where_the_finger_is_when_the_control_takes_it() {
        let mut state = taken();
        assert_eq!(state.moved(&[finger(1, 108.0, 50.0)], false), Move::Early);
        let moved = |state: &mut State, x| state.moved(&[finger(1, x, 50.0)], true);
        assert_eq!(moved(&mut state, 110.0), Move::Drag { by: 2.0, all: 2.0 });
        assert_eq!(
            moved(&mut state, 105.0),
            Move::Drag {
                by: -5.0,
                all: -3.0
            }
        );
    }

    #[test]
    fn another_finger_on_the_glass_moves_nothing() {
        // The finger 7 was there first, on another control.
        let other = finger(7, 300.0, 400.0);
        let mut state = State::default();
        let down = finger(1, 100.0, 50.0);
        assert_eq!(
            state.press(&[down], &[other, down], 0.0, DOUBLE),
            Press::Taken
        );
        let both = [finger(7, 350.0, 400.0), finger(1, 104.0, 50.0)];
        assert_eq!(state.moved(&both, true), Move::Drag { by: 4.0, all: 4.0 });
        assert!(!state.ended(&[other], &[finger(1, 104.0, 50.0)], false));
        let alone = [finger(1, 105.0, 50.0)];
        assert_eq!(state.moved(&alone, true), Move::Drag { by: 1.0, all: 5.0 });
        assert!(state.ended(&alone, &[], false));
        assert_eq!(state.moved(&alone, true), Move::Other);
    }

    #[test]
    fn a_second_finger_on_a_held_control_is_no_press_and_no_tap() {
        let mut state = taken();
        let (first, second) = (finger(1, 100.0, 50.0), finger(2, 101.0, 50.0));
        assert_eq!(
            state.press(&[second], &[first, second], 1_100.0, DOUBLE),
            Press::Second
        );
        assert!(!state.ended(&[second], &[first], false));
        assert!(state.ended(&[first], &[], false));
        assert_eq!(state.press(&[], &[], 1_200.0, DOUBLE), Press::Second);
    }

    #[test]
    fn a_finger_whose_end_was_never_told_holds_nothing() {
        let mut state = taken();
        let new = [finger(2, 200.0, 50.0)];
        assert_eq!(state.press(&new, &new, 3_000.0, DOUBLE), Press::Taken);
        // A browser may give the new finger the number of the lost one.
        let same = [finger(2, 10.0, 50.0)];
        assert_eq!(state.press(&same, &same, 6_000.0, DOUBLE), Press::Taken);
        assert_eq!(
            state.moved(&[finger(2, 11.0, 50.0)], true),
            Move::Drag { by: 1.0, all: 1.0 }
        );
        // An end that is told only by its absence is one too.
        assert!(state.ended(&[], &[], false));
    }

    /// The parts of a browser's own slider each tell of both fingers.
    #[test]
    fn two_fingers_told_twice_in_one_moment_are_no_double_tap() {
        let both = [finger(1, 100.0, 50.0), finger(2, 101.0, 50.0)];
        let mut state = State::default();
        assert_eq!(state.press(&both, &both, 1_000.0, DOUBLE), Press::Taken);
        assert_eq!(state.press(&both, &both, 1_019.0, DOUBLE), Press::Second);
        // Later it is another finger with the same number.
        assert_eq!(state.press(&both, &both, 1_020.0, DOUBLE), Press::Double);
    }

    #[test]
    fn a_pointer_holds_a_control_as_a_finger_does() {
        let (first, second) = (finger(1, 100.0, 50.0), finger(2, 101.0, 50.0));
        let mut state = State::default();
        assert_eq!(state.pointer_press(first, true, 0.0, DOUBLE), Press::Taken);
        assert_eq!(
            state.pointer_press(second, false, 100.0, DOUBLE),
            Press::Second
        );
        assert_eq!(state.moved(&[second], true), Move::Other);
        assert!(!state.pointer_ended(second, false));
        assert!(state.pointer_ended(first, false));
        // A finger elsewhere on the glass is the first one then.
        assert_eq!(
            state.pointer_press(second, false, 900.0, DOUBLE),
            Press::Taken
        );
        // Nobody told that it was lifted.
        assert_eq!(
            state.pointer_press(first, true, 2_000.0, DOUBLE),
            Press::Taken
        );
        assert!(state.pointer_ended(first, true));
        assert_eq!(
            state.pointer_press(first, true, 2_100.0, DOUBLE),
            Press::Taken
        );
    }

    /// What a second tap at `x`, `ms` after the first one, is.
    fn second_tap(state: &mut State, x: f64, ms: f64, double: Option<DoubleTap>) -> Press {
        let gone = [finger(1, 100.0, 50.0)];
        state.ended(&gone, &[], false);
        let down = [finger(2, x, 50.0)];
        state.press(&down, &down, 1_000.0 + ms, double)
    }

    #[test]
    fn two_taps_close_together_are_a_double_tap() {
        assert_eq!(
            second_tap(&mut taken(), 129.0, 499.0, DOUBLE),
            Press::Double
        );
        assert_eq!(second_tap(&mut taken(), 130.0, 499.0, DOUBLE), Press::Taken);
        assert_eq!(second_tap(&mut taken(), 100.0, 500.0, DOUBLE), Press::Taken);
        assert_eq!(second_tap(&mut taken(), 100.0, 100.0, None), Press::Taken);
        // The third one is a first one again.
        let mut state = taken();
        assert_eq!(second_tap(&mut state, 100.0, 100.0, DOUBLE), Press::Double);
        assert!(state.ended(&[finger(2, 100.0, 50.0)], &[], false));
        assert_eq!(second_tap(&mut state, 100.0, 200.0, DOUBLE), Press::Taken);
    }

    #[test]
    fn a_swipe_scrolls_and_is_no_tap() {
        let mut state = taken();
        assert_eq!(state.moved(&[finger(1, 103.0, 63.0)], false), Move::Early);
        assert_eq!(state.moved(&[finger(1, 103.0, 36.0)], false), Move::Scroll);
        assert_eq!(second_tap(&mut state, 100.0, 100.0, DOUBLE), Press::Taken);
        // Held already, the same way is a drag.
        assert_eq!(
            taken().moved(&[finger(1, 103.0, 80.0)], true),
            Move::Drag { by: 3.0, all: 3.0 }
        );
    }

    #[test]
    fn a_drag_and_what_the_browser_took_are_no_taps() {
        // A tap may stray while nothing moves yet, and roll a little after
        // that; what went further was a drag.
        for (x, is_active, then) in [
            (130.0, false, Press::Double),
            (131.0, false, Press::Taken),
            (104.0, true, Press::Double),
            (105.0, true, Press::Taken),
            (95.0, true, Press::Taken),
            (100.0, true, Press::Double),
        ] {
            let mut state = taken();
            state.moved(&[finger(1, x, 50.0)], is_active);
            assert_eq!(second_tap(&mut state, 100.0, 300.0, DOUBLE), then, "{x}");
        }
        let mut state = taken();
        assert!(state.ended(&[finger(1, 100.0, 50.0)], &[], true));
        assert_eq!(second_tap(&mut state, 100.0, 300.0, DOUBLE), Press::Taken);
    }
}
