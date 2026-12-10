//! Records which controls are used (#150; the rules are
//! `iem_core::usage`). One set of capture-phase listeners on the document
//! covers every element with a `data-control` id, a new one too;
//! `scripts/check_ui_controls.py` refuses a control without one.
//!
//! A control that is held and dragged (`data-gesture`: faders, pan, EQ,
//! limiter level, Talk) fires no useful click: its press and release count.
//!
//! The events go to the server every 10 s, when a batch is full, and when
//! the page is hidden. A send that fails is dropped: this is statistics,
//! never an error to show. An automated browser (`navigator.webdriver`:
//! Playwright, the live gate) records nothing.

use std::cell::RefCell;

use iem_core::usage::{MAX_BATCH, PATH, Presses, UsageEvent, UsageKind, UsagePage, is_control_id};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

const FLUSH_MS: u32 = 10_000;

/// A use that waits to be sent, with the page's time of it.
struct Waiting {
    at_ms: f64,
    page: UsagePage,
    control: String,
    kind: UsageKind,
}

thread_local! {
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
    static PRESSES: RefCell<Presses> = RefCell::new(Presses::default());
}

/// Installs the listeners for the page's life (once, from `main`).
pub fn install() {
    let Some(window) = web_sys::window() else {
        return;
    };
    let automated =
        js_sys::Reflect::get(&window.navigator(), &"webdriver".into()).is_ok_and(|v| v.is_truthy());
    let Some(document) = window.document().filter(|_| !automated) else {
        return;
    };
    let listen = |name: &str, handler: fn(&web_sys::Event)| {
        let closure = Closure::wrap(
            Box::new(move |ev: web_sys::Event| handler(&ev)) as Box<dyn FnMut(web_sys::Event)>
        );
        // Capture: before the control's own handler, which may change the
        // page or stop the event.
        let _ = document.add_event_listener_with_callback_and_bool(
            name,
            closure.as_ref().unchecked_ref(),
            true,
        );
        closure.forget();
    };
    listen("click", |ev| {
        if let Some(c) = control_of(ev).filter(|c| !c.gesture && !c.field) {
            record(c.id, UsageKind::Click);
        }
    });
    listen("change", |ev| {
        if let Some(c) = control_of(ev).filter(|c| !c.gesture) {
            record(c.id, UsageKind::Change);
        }
    });
    listen("pointerdown", |ev| {
        if let Some(c) = control_of(ev).filter(|c| c.gesture) {
            PRESSES.with_borrow_mut(|p| p.pressed(c.id, js_sys::Date::now()));
        }
    });
    listen("pointerup", |_| {
        let used = PRESSES.with_borrow_mut(|p| p.released(js_sys::Date::now()));
        if let Some(control) = used {
            record(control, UsageKind::Gesture);
        }
    });
    listen("pointercancel", |_| {
        PRESSES.with_borrow_mut(Presses::cancelled);
    });
    listen("visibilitychange", |_| {
        let hidden = web_sys::window()
            .and_then(|w| w.document())
            .is_some_and(|d| d.hidden());
        if hidden {
            flush();
        }
    });
    gloo_timers::callback::Interval::new(FLUSH_MS, flush).forget();
}

struct Control {
    id: String,
    /// Held and dragged, not clicked.
    gesture: bool,
    /// A form field: its change is the use, not the click into it.
    field: bool,
}

/// The control a person's event reached; none for an event made by code
/// (the photo button clicks its hidden file input).
fn control_of(ev: &web_sys::Event) -> Option<Control> {
    if !ev.is_trusted() {
        return None;
    }
    let target: web_sys::Element = ev.target()?.dyn_into().ok()?;
    let element = target.closest("[data-control]").ok()??;
    Some(Control {
        id: element.get_attribute("data-control")?,
        gesture: element.has_attribute("data-gesture"),
        field: matches!(element.tag_name().as_str(), "INPUT" | "SELECT" | "TEXTAREA"),
    })
}

fn record(control: String, kind: UsageKind) {
    // The server refuses a whole batch with a malformed id in it.
    if !is_control_id(&control) {
        return;
    }
    let path = web_sys::window()
        .and_then(|w| w.location().pathname().ok())
        .unwrap_or_default();
    let full = WAITING.with_borrow_mut(|waiting| {
        waiting.push(Waiting {
            at_ms: js_sys::Date::now(),
            page: UsagePage::of(&path),
            control,
            kind,
        });
        waiting.len() >= MAX_BATCH
    });
    if full {
        flush();
    }
}

/// Hands what waits to the browser, which sends it even when the page is
/// being closed.
fn flush() {
    let waiting = WAITING.take();
    if waiting.is_empty() {
        return;
    }
    let now = js_sys::Date::now();
    let events: Vec<UsageEvent> = waiting
        .into_iter()
        .map(|w| UsageEvent {
            age_ms: (now - w.at_ms).max(0.0) as u64,
            page: w.page,
            control: w.control,
            kind: w.kind,
        })
        .collect();
    let Ok(body) = serde_json::to_string(&events) else {
        return;
    };
    let options = web_sys::BlobPropertyBag::new();
    options.set_type("application/json");
    let parts = js_sys::Array::of1(&body.into());
    if let (Some(window), Ok(blob)) = (
        web_sys::window(),
        web_sys::Blob::new_with_str_sequence_and_options(&parts, &options),
    ) {
        let _ = window
            .navigator()
            .send_beacon_with_opt_blob(PATH, Some(&blob));
    }
}
