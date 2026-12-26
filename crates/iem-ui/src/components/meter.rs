//! Stereo VU Meter component — two thin gradient bars with ballistics and peak hold
//!
//! How a level rises, falls (20 dB/s) and leaves its peak for 1.5 s is `wstack_look::Fall`.
//!
//! All meter animations run in a single shared `requestAnimationFrame` loop
//! instead of per-component `setInterval` timers. This reduces ~1500 timer
//! callbacks/sec (50 meters × 30fps) down to 1 RAF callback at display refresh rate.

use leptos::prelude::*;
use std::cell::{Cell, RefCell};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wstack_look::{Fall, Scale, Shown};

/// The bar's way in dB.
const WAY: Scale = Scale::even(-60.0, 6.0);

/// A linear amplitude in dB; silence is −∞.
fn decibels(level: f32) -> f64 {
    20.0 * f64::from(level).log10()
}

/// Where a level stands on the bar, in percent.
fn percent(db: f64) -> f64 {
    WAY.part(db) * 100.0
}

// ── Shared animation loop (single RAF for all meters) ───────────────────

/// One registered bar (L or R).
struct Bar {
    /// Read the input level from this signal (get_untracked)
    level: Signal<f32>,
    /// Write what is to be seen back to this signal
    shown: RwSignal<Shown>,
    fall: Fall,
}

impl Bar {
    /// The next picture, `ms` after the last one.
    fn turn(&mut self, ms: f64) {
        let level = self.level.try_get_untracked().unwrap_or(0.0);
        let new = self.fall.step(decibels(level), ms);
        if self.shown.try_get_untracked().is_some_and(|old| old != new) {
            let _ = self.shown.try_set(new);
        }
    }
}

/// One registered meter (L+R pair).
struct MeterEntry {
    bars: [Bar; 2],
    /// Unique ID for unregistration
    id: usize,
}

thread_local! {
    static REGISTRY: RefCell<Vec<MeterEntry>> = const { RefCell::new(Vec::new()) };
    static NEXT_ID: Cell<usize> = const { Cell::new(0) };
    static RAF_HANDLE: Cell<i32> = const { Cell::new(0) };
    static RAF_RUNNING: Cell<bool> = const { Cell::new(false) };
    static LAST_TICK_TIME: Cell<f64> = const { Cell::new(0.0) };
}

/// Register a meter and ensure the shared RAF loop is running.
/// Returns an ID for later unregistration.
fn register_meter(bars: [Bar; 2]) -> usize {
    let id = NEXT_ID.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });

    REGISTRY.with(|reg| reg.borrow_mut().push(MeterEntry { bars, id }));

    ensure_raf_running();
    id
}

/// Unregister a meter. Stops the RAF loop if no meters remain.
fn unregister_meter(id: usize) {
    REGISTRY.with(|reg| {
        reg.borrow_mut().retain(|e| e.id != id);
    });

    let count = REGISTRY.with(|reg| reg.borrow().len());
    if count == 0 {
        stop_raf();
    }
}

fn ensure_raf_running() {
    RAF_RUNNING.with(|running| {
        if !running.get() {
            running.set(true);
            LAST_TICK_TIME.with(|t| t.set(js_sys::Date::now()));
            schedule_raf();
        }
    });
}

fn stop_raf() {
    RAF_RUNNING.with(|running| {
        if running.get() {
            running.set(false);
            let handle = RAF_HANDLE.with(|h| h.get());
            if handle != 0 {
                if let Some(w) = web_sys::window() {
                    let _ = w.cancel_animation_frame(handle);
                }
                RAF_HANDLE.with(|h| h.set(0));
            }
        }
    });
}

fn schedule_raf() {
    let closure = Closure::once_into_js(move || {
        tick_all_meters();
    });
    if let Some(w) = web_sys::window() {
        let handle = w
            .request_animation_frame(closure.as_ref().unchecked_ref())
            .unwrap_or(0);
        RAF_HANDLE.with(|h| h.set(handle));
    }
}

/// Single RAF callback that processes ALL registered meters.
fn tick_all_meters() {
    let still_running = RAF_RUNNING.with(|r| r.get());
    if !still_running {
        return;
    }

    let now = js_sys::Date::now();
    let dt_ms = LAST_TICK_TIME.with(|t| {
        let prev = t.get();
        t.set(now);
        (now - prev).clamp(1.0, 100.0) // clamp to avoid huge jumps
    });
    REGISTRY.with(|reg| {
        for entry in reg.borrow_mut().iter_mut() {
            for bar in &mut entry.bars {
                bar.turn(dt_ms);
            }
        }
    });

    // Schedule next frame
    schedule_raf();
}

/// Stereo VU meter with ballistics and peak hold
#[component]
pub fn Meter(
    /// Left channel peak level (0.0 to 1.0+)
    level_l: Signal<f32>,
    /// Right channel peak level (0.0 to 1.0+)
    level_r: Signal<f32>,
) -> impl IntoView {
    // Nothing to see yet
    let floor = WAY.ends().0;
    let bars = [level_l, level_r].map(|level| Bar {
        level,
        shown: RwSignal::new(Shown {
            level: floor,
            top: floor,
        }),
        fall: Fall::new(floor),
    });
    let shown = [bars[0].shown, bars[1].shown];

    // Register with the shared animation loop
    let meter_id = register_meter(bars);
    on_cleanup(move || {
        unregister_meter(meter_id);
    });

    let drawn = shown.map(|shown| {
        view! {
            <div class="meter-bar">
                <div
                    class="meter-fill"
                    style=move || format!("width:{}%", percent(shown.get().level))
                />
                <div
                    class="meter-peak"
                    style=move || {
                        let pct = percent(shown.get().top);
                        if pct < 0.5 {
                            "display:none".to_string()
                        } else {
                            format!("left:{}%", pct)
                        }
                    }
                />
            </div>
        }
    });
    view! { <div class="meter-stereo">{drawn}</div> }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture at ~30 fps
    const TICK_MS: f64 = 33.0;

    /// A meter at `level` (linear), as the band sees it.
    fn at(level: f32) -> Fall {
        let mut fall = Fall::new(WAY.ends().0);
        fall.step(decibels(level), TICK_MS);
        fall
    }

    /// What it shows after `ticks` pictures more at `level`.
    fn after(fall: &mut Fall, level: f32, ticks: u32) -> Shown {
        (0..ticks).fold(fall.step(decibels(level), 0.0), |_, _| {
            fall.step(decibels(level), TICK_MS)
        })
    }

    #[test]
    fn a_level_rises_at_once() {
        let shown = after(&mut at(0.0), 0.8, 1);
        assert!((shown.level - decibels(0.8)).abs() < 1e-9);
        assert_eq!(shown.level, shown.top);
    }

    #[test]
    fn it_falls_20_db_a_second_to_nothing() {
        let mut fall = at(1.0);
        let second = after(&mut fall, 0.0, 30); // 990 ms
        assert!((second.level - -19.8).abs() < 1e-6, "{second:?}");
        assert_eq!(percent(after(&mut fall, 0.0, 70).level), 0.0);
    }

    #[test]
    fn its_peak_stays_for_a_second_and_a_half_and_falls_then() {
        let mut fall = at(1.0);
        assert_eq!(after(&mut fall, 0.0, 45).top, 0.0); // 1485 ms
        let later = after(&mut fall, 0.0, 30).top; // 2475 ms
        assert!((later - -19.5).abs() < 1e-6, "{later}");
    }

    #[test]
    fn a_steady_level_stands_still() {
        let mut fall = at(0.5);
        let first = after(&mut fall, 0.5, 1);
        for _ in 0..100 {
            assert_eq!(after(&mut fall, 0.5, 1), first);
        }
    }

    #[test]
    fn a_bar_shows_its_level() {
        let component = Owner::new();
        component.with(|| {
            let level = RwSignal::new(1.0_f32);
            let nothing = Shown {
                level: -60.0,
                top: -60.0,
            };
            let mut bar = Bar {
                level: level.into(),
                shown: RwSignal::new(nothing),
                fall: Fall::new(-60.0),
            };
            bar.turn(TICK_MS);
            assert_eq!(bar.shown.get_untracked().level, 0.0);
            let _ = level.try_set(0.0);
            bar.turn(500.0);
            let shown = bar.shown.get_untracked();
            assert_eq!((shown.level, shown.top), (-10.0, 0.0));
        });
    }

    #[test]
    fn silence_and_what_is_no_number_show_nothing() {
        for nothing in [0.0, 0.00001, 0.001, -1.0, f32::NAN] {
            let shown = after(&mut at(0.0), nothing, 1);
            assert!(percent(shown.level) < 1e-3, "{nothing}");
        }
    }

    #[test]
    fn the_way_goes_from_minus_60_to_6_db() {
        // 0 dB is at 60/66 of it.
        assert!((percent(decibels(1.0)) - 90.909).abs() < 0.001);
        assert_eq!(percent(decibels(2.0)), 100.0, "+6 dB");
        assert_eq!(percent(decibels(10.0)), 100.0);
        assert_eq!(percent(-60.0), 0.0);
    }
}
