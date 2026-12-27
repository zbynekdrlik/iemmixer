//! Custom div-based fader component with touch-safe activation delay
//!
//! Replaces native `<input type="range">` to eliminate browser jump-to-click
//! behavior and enable fill-bar visualization. Implements a 150ms activation
//! pattern for BOTH touch AND mouse — ALL movement is relative-only.
//! No absolute positioning jumps on any platform.
//!
//! Double-tap (touch) or double-click (mouse) triggers smooth animation to 0dB.

use leptos::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use web_sys::TouchEvent;

use super::grip::{DoubleTap, Grip, Move, Press, keep_from_browser};

/// Activation delay in milliseconds — reduced from 300ms for snappier stage feel
const ACTIVATION_DELAY_MS: u32 = 150;

/// Time window to ignore synthesized mouse events after touch (ms)
const TOUCH_MOUSE_GUARD_MS: f64 = 500.0;

/// Two taps that take the fader to 0 dB
const DOUBLE_TAP: DoubleTap = DoubleTap {
    within_ms: 500.0,
    within_px: 30.0,
};

/// Animation tick interval in ms (20 ticks/sec, matches WS throttle)
const ANIMATION_TICK_MS: u32 = 50;

/// dB step per animation tick (1.0 dB/tick × 20 ticks/sec = 20 dB/sec)
const ANIMATION_STEP_DB: f32 = 1.0;

/// Target dB for double-tap animation
const ANIMATION_TARGET_DB: f32 = 0.0;

/// Convert a dB value to a percentage position on the fader track
fn value_to_percent(value: f32, min: f32, max: f32) -> f32 {
    ((value - min) / (max - min) * 100.0).clamp(0.0, 100.0)
}

/// Quantize to 0.2 dB steps (displays only .0/.2/.4/.6/.8 — eliminates odd tenths)
fn quantize(value: f32) -> f32 {
    (value * 5.0).round() / 5.0
}

/// Detect if raw position crossed an integer dB boundary.
/// Returns Some(integer) if crossed, None otherwise.
fn crossed_integer(prev_raw: f32, new_raw: f32) -> Option<f32> {
    if prev_raw == new_raw {
        return None;
    }
    let (lo, hi) = if new_raw > prev_raw {
        (prev_raw, new_raw)
    } else {
        (new_raw, prev_raw)
    };
    // Check if any integer lies in (lo, hi] (moving up) or [lo, hi) (moving down)
    let lo_ceil = lo.ceil();
    if lo_ceil > lo && lo_ceil <= hi {
        // There's at least one integer boundary in the range
        // Return the first one crossed in the direction of movement
        if new_raw > prev_raw {
            Some(lo_ceil) // Moving up: first integer above prev
        } else {
            Some(hi.floor()) // Moving down: first integer below prev
        }
    } else {
        None
    }
}

/// The value a drag from `prev_raw` to `new_raw` shows: a whole dB that it
/// crossed, else the nearest step.
fn dragged_value(prev_raw: f32, new_raw: f32) -> f32 {
    crossed_integer(prev_raw, new_raw).unwrap_or_else(|| quantize(new_raw))
}

/// A drag by `by` dB: the new unrounded value on the way `(min, max)`, and
/// what to set, if anything. Against an end nothing moves, and a value shown
/// outside the way stays there: the end would be another value (#190).
///
/// A move over several whole dB stops at the first one; the next move, also
/// one that goes nowhere, catches up with the finger.
fn dragged(raw: f32, by: f32, shown: f32, (min, max): (f32, f32)) -> (f32, Option<f32>) {
    if by == 0.0 && raw == shown {
        return (raw, None);
    }
    let raw = raw.clamp(min, max);
    let new_raw = (raw + by).clamp(min, max);
    let new = dragged_value(raw, new_raw);
    (new_raw, (new != shown.clamp(min, max)).then_some(new))
}

/// Horizontal fader component with touch-safe activation
///
/// Both touch and mouse use the same interaction model:
/// - Press and release before 150ms: NO change (prevents accidental jumps)
/// - Press and hold 150ms+: Fader activates with visual feedback, relative movement
/// - All movement is relative — fader never jumps to click/tap position
/// - Double-tap (touch) or double-click (mouse): Smooth animation to 0dB
#[component]
pub fn Fader(
    /// The control's id in the usage log (#150)
    control: &'static str,
    /// Current value in dB (reactive signal)
    value: Signal<f32>,
    /// Minimum value (default -60)
    #[prop(default = -60.0)]
    min: f32,
    /// Maximum value (default 12)
    #[prop(default = 12.0)]
    max: f32,
    /// Called when value changes
    on_change: Callback<f32>,
    /// Fires true on activation (150ms hold), false on release
    #[prop(optional)]
    on_activate: Option<Callback<bool>>,
    /// Fires true on touchstart/mousedown, false on touchend/mouseup
    #[prop(optional)]
    on_touch_state: Option<Callback<bool>>,
    /// Whether double-tap to 0dB is enabled
    #[prop(default = true.into())]
    double_tap_enabled: Signal<bool>,
) -> impl IntoView {
    let (local_value, set_local_value) = signal(value.get_untracked());
    let (is_activated, set_is_activated) = signal(false);
    let (is_pending, set_is_pending) = signal(false);
    let (is_touch_interaction, set_is_touch_interaction) = signal(false);
    let (is_animating, set_is_animating) = signal(false);

    // Raw (unquantized) drag accumulator — prevents quantization error compounding
    // that causes integer dB values (e.g., -4.0) to be skipped during drag
    let raw_drag_value = StoredValue::new(0.0_f32);

    // Store the timeout handle so we can cancel it
    let timeout_handle: Rc<RefCell<Option<gloo_timers::callback::Timeout>>> =
        Rc::new(RefCell::new(None));

    // The finger on it, and the mouse's last x
    let grip = Grip::new();
    let mouse_x: Rc<Cell<f64>> = Rc::new(Cell::new(0.0));

    // Timestamp of last touch event — guards against synthesized mouse events
    let last_touch_time: Rc<RefCell<f64>> = Rc::new(RefCell::new(0.0));

    // Animation state
    let animation_handle: Rc<RefCell<Option<gloo_timers::callback::Interval>>> =
        Rc::new(RefCell::new(None));

    // Guard: blocks Effect from overwriting local_value for 300ms after animation completes
    let animation_guard_time: Rc<RefCell<f64>> = Rc::new(RefCell::new(0.0));

    // Node ref for measuring track dimensions
    let track_ref = NodeRef::<leptos::html::Div>::new();

    // --- Rc clones for animation ---
    let animation_handle_dbl = animation_handle.clone();
    let animation_guard_time_effect = animation_guard_time.clone();
    let animation_guard_time_anim = animation_guard_time.clone();
    let animation_guard_time_dbl = animation_guard_time.clone();

    // Update local value when external signal changes (but only if not actively touching
    // and not animating, and not within 300ms guard after animation)
    Effect::new(move |_| {
        let guard_active = js_sys::Date::now() - *animation_guard_time_effect.borrow() < 300.0;
        if !is_activated.get()
            && !is_pending.get()
            && !is_touch_interaction.get()
            && !is_animating.get()
            && !guard_active
        {
            let _ = set_local_value.try_set(value.get());
        }
    });

    // --- Helper: start animation toward 0dB ---
    let start_animation = {
        let animation_handle_start = animation_handle.clone();
        let animation_guard_start = animation_guard_time_anim;
        move || {
            // Cancel any existing animation
            animation_handle_start.borrow_mut().take();

            let _ = set_is_animating.try_set(true);
            if let Some(cb) = on_touch_state {
                cb.run(true); // prevents server echo
            }

            let animation_handle_inner = animation_handle_start.clone();
            let animation_guard_inner = animation_guard_start.clone();

            let interval = gloo_timers::callback::Interval::new(ANIMATION_TICK_MS, move || {
                let current = local_value.get_untracked();
                let diff = ANIMATION_TARGET_DB - current;

                if diff.abs() < ANIMATION_STEP_DB {
                    // Close enough — snap to target and stop
                    let _ = set_local_value.try_set(ANIMATION_TARGET_DB);
                    on_change.run(ANIMATION_TARGET_DB);
                    // Stop animation
                    animation_handle_inner.borrow_mut().take();
                    let _ = set_is_animating.try_set(false);
                    // Set guard time to block Effect overwrite
                    *animation_guard_inner.borrow_mut() = js_sys::Date::now();
                    if let Some(cb) = on_touch_state {
                        cb.run(false);
                    }
                } else {
                    // Step toward target
                    let step = if diff > 0.0 {
                        ANIMATION_STEP_DB
                    } else {
                        -ANIMATION_STEP_DB
                    };
                    let new_val = quantize(current + step);
                    let _ = set_local_value.try_set(new_val);
                    on_change.run(new_val);
                }
            });

            *animation_handle_start.borrow_mut() = Some(interval);
        }
    };

    let start_animation_ts = start_animation.clone();
    let start_animation_dbl = start_animation;

    // Another tab takes the control away on its way to 0 dB: the timer would go on
    // and read what is gone, which ends the whole page.
    // So would the one of a mouse button held for less than 150 ms.
    let running = StoredValue::new_local((animation_handle.clone(), timeout_handle.clone()));
    on_cleanup(move || {
        if let Some((animation, hold)) = running.try_get_value() {
            animation.borrow_mut().take();
            hold.borrow_mut().take();
        }
        // The strip's guard against the server's values ends as after a release.
        let is_held = [is_animating, is_touch_interaction, is_pending, is_activated]
            .iter()
            .any(|state| state.try_get_untracked().unwrap_or(false));
        if is_held && let Some(cb) = on_touch_state {
            cb.run(false);
        }
    });

    // --- Helper: cancel animation (called on touch/mouse interrupt) ---
    let cancel_animation = {
        let animation_handle_cancel = animation_handle.clone();
        move || {
            if is_animating.get_untracked() {
                animation_handle_cancel.borrow_mut().take();
                let _ = set_is_animating.try_set(false);
                // Note: no on_touch_state(false) here — the touchstart/mousedown
                // handler immediately calls on_touch_state(true) itself
            }
        }
    };

    let cancel_animation_ts = cancel_animation.clone();
    let cancel_animation_md = cancel_animation;

    // --- Helper: move by `px` of the track, from wherever it is ---
    let drag_by = move |px: f64| {
        let Some(track) = track_ref.get_untracked() else {
            return;
        };
        let by = (px / track.get_bounding_client_rect().width()) as f32 * (max - min);
        // Use raw (unquantized) accumulator to prevent skipping integer dB values
        let Some(raw) = raw_drag_value.try_get_value() else {
            return;
        };
        let (new_raw, new) = dragged(raw, by, local_value.get_untracked(), (min, max));
        let _ = raw_drag_value.try_set_value(new_raw);
        if let Some(new) = new {
            let _ = set_local_value.try_set(new);
            on_change.run(new);
        }
    };

    // --- Helper: nothing holds it any more ---
    let let_go = {
        let timeout_handle = timeout_handle.clone();
        move || {
            *timeout_handle.borrow_mut() = None;
            let _ = set_is_pending.try_set(false);
            if is_activated.try_get_untracked().unwrap_or(false)
                && let Some(cb) = on_activate
            {
                cb.run(false);
            }
            let _ = set_is_activated.try_set(false);
        }
    };

    // --- Rc clones for each closure ---

    let timeout_handle_ts = timeout_handle.clone();
    let timeout_handle_tm = timeout_handle.clone();
    let timeout_handle_md = timeout_handle;

    let let_go_ts = let_go.clone();
    let let_go_te = let_go.clone();
    let let_go_md = let_go;

    let last_touch_time_ts = last_touch_time.clone();
    let last_touch_time_te = last_touch_time.clone();
    let last_touch_time_md = last_touch_time; // mousedown (last user)

    // --- Touch handlers ---

    let handle_touchstart = move |ev: TouchEvent| {
        let now = js_sys::Date::now();
        *last_touch_time_ts.borrow_mut() = now;

        let double = double_tap_enabled
            .try_get_untracked()
            .unwrap_or(false)
            .then_some(DOUBLE_TAP);
        let press = grip.press(&ev, now, double);
        if press == Press::Second {
            return;
        }
        // Cancel any running animation first, and a hold whose end was never told
        cancel_animation_ts();
        let_go_ts();
        let _ = set_is_touch_interaction.try_set(true);

        if press == Press::Double {
            keep_from_browser(&ev);
            start_animation_ts();
            return;
        }

        let _ = raw_drag_value.try_set_value(local_value.get_untracked());
        let _ = set_is_pending.try_set(true);

        if let Some(cb) = on_touch_state {
            cb.run(true);
        }

        let timeout = gloo_timers::callback::Timeout::new(ACTIVATION_DELAY_MS, move || {
            let _ = set_is_activated.try_set(true);
            let _ = set_is_pending.try_set(false);

            if let Some(cb) = on_activate {
                cb.run(true);
            }

            // Haptic feedback
            if let Some(window) = web_sys::window() {
                let navigator = window.navigator();
                let _ = navigator.vibrate_with_duration(50);
            }
        });

        *timeout_handle_ts.borrow_mut() = Some(timeout);
    };

    let handle_touchmove = move |ev: TouchEvent| {
        match grip.moved(&ev, is_activated.try_get_untracked().unwrap_or(false)) {
            Move::Other | Move::Early => {}
            Move::Scroll => {
                *timeout_handle_tm.borrow_mut() = None;
                let _ = set_is_pending.try_set(false);
            }
            Move::Drag { by, .. } => {
                // Activated — prevent scroll and use relative positioning
                keep_from_browser(&ev);
                drag_by(by);
            }
        }
    };

    // touchend and touchcancel
    let handle_touchend = move |ev: TouchEvent| {
        *last_touch_time_te.borrow_mut() = js_sys::Date::now();
        if !grip.ended(&ev) {
            return;
        }
        let_go_te();
        let _ = set_is_touch_interaction.try_set(false);

        // Don't fire on_touch_state(false) if animation is running
        // (animation manages its own touch state lifecycle)
        if !is_animating.get_untracked()
            && let Some(cb) = on_touch_state
        {
            cb.run(false);
        }
    };

    // --- Mouse handler (150ms activation, relative movement — same as touch) ---

    // Store document-level closures to remove them on mouseup (prevents listener leak)
    let mouse_move_closure: crate::components::MouseCallbackSlot = Rc::new(RefCell::new(None));
    let mouse_up_closure: crate::components::MouseCallbackSlot = Rc::new(RefCell::new(None));
    let mm_closure_md = mouse_move_closure.clone();
    let mu_closure_md = mouse_up_closure.clone();

    let handle_mousedown = move |ev: web_sys::MouseEvent| {
        // Only handle left button, skip if touch interaction is active
        if ev.button() != 0 || is_touch_interaction.get_untracked() {
            return;
        }

        // Guard against synthesized mouse events from touch
        if js_sys::Date::now() - *last_touch_time_md.borrow() < TOUCH_MOUSE_GUARD_MS {
            return;
        }

        // Cancel any running animation
        cancel_animation_md();
        let_go_md();

        ev.prevent_default();

        let document = web_sys::window().unwrap().document().unwrap();
        let doc_target: web_sys::EventTarget = document.clone().into();

        // Clean up any previous listeners (safety net)
        if let Some(old_mc) = mm_closure_md.borrow_mut().take() {
            let _ = doc_target
                .remove_event_listener_with_callback("mousemove", old_mc.as_ref().unchecked_ref());
        }
        if let Some(old_uc) = mu_closure_md.borrow_mut().take() {
            let _ = doc_target
                .remove_event_listener_with_callback("mouseup", old_uc.as_ref().unchecked_ref());
        }

        // Save current value and mouse position — NO JUMP, relative only
        let _ = raw_drag_value.try_set_value(local_value.get_untracked());
        mouse_x.set(ev.client_x() as f64);
        let _ = set_is_pending.try_set(true);

        if let Some(cb) = on_touch_state {
            cb.run(true);
        }

        // Start 150ms activation timer (same as touch)
        let timeout = gloo_timers::callback::Timeout::new(ACTIVATION_DELAY_MS, move || {
            let _ = set_is_activated.try_set(true);
            let _ = set_is_pending.try_set(false);

            if let Some(cb) = on_activate {
                cb.run(true);
            }
        });

        *timeout_handle_md.borrow_mut() = Some(timeout);

        // Clone Rcs for inner closures
        let mouse_x = mouse_x.clone();
        let let_go = let_go_md.clone();
        let release = move || {
            let_go();
            // Not after another tab took the fader away.
            if is_pending.try_get_untracked().is_some()
                && let Some(cb) = on_touch_state
            {
                cb.run(false);
            }
        };
        let release_mm = release.clone();
        let mm_cleanup = mm_closure_md.clone();
        let mu_cleanup = mu_closure_md.clone();
        let doc_cleanup = doc_target.clone();

        // mousemove: RELATIVE movement from the last x (no absolute positioning)
        let mc = Closure::wrap(Box::new(move |ev: web_sys::MouseEvent| {
            let current_x = ev.client_x() as f64;
            let by = current_x - mouse_x.replace(current_x);
            if !is_activated.try_get_untracked().unwrap_or(false) {
                return;
            }
            // Let go where the page did not see it, such as over the browser's menu.
            if ev.buttons() & 1 == 0 {
                release_mm();
            } else {
                drag_by(by);
            }
        }) as Box<dyn FnMut(web_sys::MouseEvent)>);

        let _ =
            doc_target.add_event_listener_with_callback("mousemove", mc.as_ref().unchecked_ref());
        *mm_closure_md.borrow_mut() = Some(mc);

        // mouseup: cleanup listeners and state
        let uc = Closure::wrap(Box::new(move |_ev: web_sys::MouseEvent| {
            release();

            // Remove mousemove listener
            if let Some(mc) = mm_cleanup.borrow_mut().take() {
                let _ = doc_cleanup
                    .remove_event_listener_with_callback("mousemove", mc.as_ref().unchecked_ref());
            }
            // This mouseup listener goes too: off the document first, then
            // dropped (freed once this call returns). Dropping it while still
            // registered made the next mouseup anywhere call a freed closure.
            if let Some(uc) = mu_cleanup.borrow_mut().take() {
                let _ = doc_cleanup
                    .remove_event_listener_with_callback("mouseup", uc.as_ref().unchecked_ref());
            }
        }) as Box<dyn FnMut(web_sys::MouseEvent)>);

        let _ = doc_target.add_event_listener_with_callback("mouseup", uc.as_ref().unchecked_ref());
        *mu_closure_md.borrow_mut() = Some(uc);
    };

    // Desktop double-click to animate to 0dB
    let handle_dblclick = move |_ev: web_sys::MouseEvent| {
        if !double_tap_enabled.get_untracked() {
            return;
        }
        // Cancel any existing animation
        animation_handle_dbl.borrow_mut().take();
        // Guard time for Effect
        *animation_guard_time_dbl.borrow_mut() = js_sys::Date::now();
        start_animation_dbl();
    };

    // Compute percentage for rendering
    let pct = move || value_to_percent(local_value.get(), min, max);

    view! {
        <div
            node_ref=track_ref
            class=move || {
                let mut classes = vec!["fader-track"];
                if is_pending.get() { classes.push("activating"); }
                if is_activated.get() { classes.push("active"); }
                if is_animating.get() { classes.push("animating"); }
                classes.join(" ")
            }
            data-control=control
            data-gesture=move || if double_tap_enabled.get() { "double-tap" } else { "hold" }
            on:touchstart=handle_touchstart
            on:touchmove=handle_touchmove
            on:touchend=handle_touchend.clone()
            on:touchcancel=handle_touchend
            on:mousedown=handle_mousedown
            on:dblclick=handle_dblclick
        >
            <div class="fader-fill" style=move || format!("width:{}%", pct()) />
            <div class="fader-handle" style=move || format!("left:{}%", pct()) />
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_zero_db_marker_position() {
        let pct = value_to_percent(0.0, -60.0, 12.0);
        assert!(
            (pct - 83.33).abs() < 0.1,
            "0 dB should be at ~83.33%, got {pct}"
        );
    }

    #[test]
    fn test_value_to_percent_boundaries() {
        assert!((value_to_percent(-60.0, -60.0, 12.0) - 0.0).abs() < 0.01);
        assert!((value_to_percent(12.0, -60.0, 12.0) - 100.0).abs() < 0.01);
    }

    #[test]
    fn test_quantize_02_db_steps() {
        assert_eq!(quantize(0.0), 0.0);
        assert_eq!(quantize(-3.3), -3.4);
        assert_eq!(quantize(-4.09), -4.0);
        assert_eq!(quantize(6.7), 6.8);
        assert_eq!(quantize(-12.0), -12.0);
        // Only .0/.2/.4/.6/.8 values should be produced
        assert_eq!(quantize(-1.1), -1.2);
        assert_eq!(quantize(-1.3), -1.4);
        // Midpoints round half away from zero (`f32::round`), like -3.3, 6.7,
        // -1.1 and -1.3 above and -1.9 below: -1.5 is -7.5 steps → -8 → -1.6,
        // and -1.7 is -8.5 steps → -9 → -1.8.
        assert_eq!(quantize(-1.5), -1.6);
        assert_eq!(quantize(-1.7), -1.8);
        assert_eq!(quantize(-1.9), -2.0);
    }

    #[test]
    fn test_crossed_integer_up() {
        assert_eq!(crossed_integer(-4.3, -3.8), Some(-4.0));
        assert_eq!(crossed_integer(-5.1, -4.9), Some(-5.0));
    }

    #[test]
    fn test_crossed_integer_down() {
        assert_eq!(crossed_integer(-3.7, -4.2), Some(-4.0));
    }

    #[test]
    fn test_crossed_integer_none() {
        assert_eq!(crossed_integer(-4.5, -4.1), None);
        assert_eq!(crossed_integer(-4.0, -4.0), None);
    }

    #[test]
    fn test_integer_db_values_reachable_with_boundary_crossing() {
        // Simulate a drag across -5.0 to -3.0 with per-pixel step of 0.257 dB
        // (typical phone: 280px wide, 72 dB range)
        // Uses the full pipeline: raw accumulator + crossed_integer + quantize
        let step = 72.0 / 280.0; // ~0.2571 dB per pixel
        let mut raw = -5.0_f32;
        let mut seen_values: Vec<f32> = vec![quantize(raw)];

        // Drag 8 pixels (covers ~2 dB)
        for _ in 0..8 {
            let prev_raw = raw;
            raw += step;
            let value = dragged_value(prev_raw, raw);
            seen_values.push(value);
        }

        // -4.0 MUST appear in the sequence (guaranteed by crossed_integer)
        assert!(
            seen_values.iter().any(|v| (*v - -4.0).abs() < f32::EPSILON),
            "Must reach -4.0 dB, but got: {:?}",
            seen_values
        );
    }

    #[test]
    fn test_quantize_only_produces_02_values() {
        // Sweep through a range and verify all outputs are on the 0.2 grid
        let step = 0.01_f32;
        let mut val = -60.0;
        while val <= 12.0 {
            let q = quantize(val);
            let remainder = (q * 5.0).round() - q * 5.0;
            assert!(
                remainder.abs() < 1e-4,
                "quantize({val}) = {q} is not on 0.2 grid"
            );
            val += step;
        }
    }

    #[test]
    fn test_all_integer_db_values_reachable_across_range() {
        // Verify that sweeping the full range with raw accumulator + crossed_integer
        // hits every integer dB value from -59 to 12
        let step = 72.0 / 280.0;
        let mut raw = -60.0_f32;
        let mut seen_values: Vec<f32> = Vec::new();

        while raw <= 12.0 {
            let prev_raw = raw;
            raw += step;
            let value = dragged_value(prev_raw, raw);
            seen_values.push(value);
        }

        // Check every integer from -59 to 11
        for target in -59..=11 {
            let target_f = target as f32;
            assert!(
                seen_values
                    .iter()
                    .any(|v| (*v - target_f).abs() < f32::EPSILON),
                "Must reach {target_f} dB, but it was skipped",
            );
        }
    }

    const WAY: (f32, f32) = (-60.0, 12.0);

    #[test]
    fn a_drag_against_the_end_leaves_a_value_that_lies_further_out() {
        for (shown, against, back, end) in [(-80.0, -9.0, 1.0, -60.0), (20.0, 9.0, -1.0, 12.0)] {
            let (raw, new) = dragged(shown, against, shown, WAY);
            assert_eq!((raw, new), (end, None));
            assert_eq!(dragged(raw, against, shown, WAY), (end, None));
            // The other way it is taken back onto the way.
            let (_, new) = dragged(raw, back, shown, WAY);
            assert_eq!(new, Some(end + back));
        }
    }

    #[test]
    fn a_fast_drag_to_the_end_gets_there_and_says_so_once() {
        // The first move stops at the whole dB that it crossed.
        let (raw, new) = dragged(-5.5, 90.0, -5.4, WAY);
        assert_eq!((raw, new), (12.0, Some(-5.0)));
        assert_eq!(dragged(raw, 1.0, -5.0, WAY), (12.0, Some(12.0)));
        assert_eq!(dragged(raw, 1.0, 12.0, WAY), (12.0, None));
    }

    #[test]
    fn a_finger_that_stops_gets_the_value_where_it_is() {
        // One move over 30 dB from a whole one shows nothing yet.
        let (raw, new) = dragged(0.0, -30.5, 0.0, WAY);
        assert_eq!((raw, new), (-30.5, None));
        assert_eq!(dragged(raw, 0.0, 0.0, WAY), (-30.5, Some(quantize(-30.5))));
        // Held without a move, a value between two steps stays.
        assert_eq!(dragged(-20.1, 0.0, -20.1, WAY), (-20.1, None));
    }

    #[test]
    fn a_drag_too_short_for_a_step_sets_nothing_yet() {
        let (raw, new) = dragged(-20.0, 0.05, -20.0, WAY);
        assert_eq!(new, None);
        assert_eq!(dragged(raw, 0.1, -20.0, WAY).1, Some(-19.8));
    }

    #[test]
    fn test_animation_constants() {
        // Animation should reach 0dB from -60dB in ~3 seconds (60 steps at 50ms)
        let steps = (60.0 / ANIMATION_STEP_DB) as u32;
        let duration_ms = steps * ANIMATION_TICK_MS;
        assert_eq!(duration_ms, 3000);
        // Animation from +12dB to 0dB should take ~0.6s
        let steps_down = (12.0 / ANIMATION_STEP_DB) as u32;
        let duration_down = steps_down * ANIMATION_TICK_MS;
        assert_eq!(duration_down, 600);
    }
}
