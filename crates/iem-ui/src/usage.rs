//! Records which controls are used (#150; the rules are
//! `iem_core::usage`). One set of capture-phase listeners on the document
//! covers every element with a `data-control` id, a new one too;
//! `scripts/check_ui_controls.py` refuses a control without one.
//!
//! A control that is held and dragged (`data-gesture`: faders, pan, EQ,
//! limiter level, Talk) fires no useful click: a press counts when the
//! control took it (it has the class `active` when the finger leaves), so a
//! finger that only scrolls the page counts nothing. Pan is also a native
//! slider that a mouse or a key moves at once: that is its change.
//!
//! The events go to the server every 10 s, when a batch is full, when the
//! page is hidden and before a logout (a mixer page's events need its
//! token). A send that fails is dropped: this is statistics, never an error
//! to show. An automated browser (`navigator.webdriver`:
//! Playwright, the live gate) records nothing.

use std::cell::{Cell, RefCell};

use iem_core::usage::{
    Gesture, MAX_BATCH, PATH, Presses, UsageEvent, UsageKind, UsagePage, is_control_id,
};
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
    /// The elements the fingers went down on, by pointer id.
    static PRESSED: RefCell<Vec<(i32, web_sys::Element)>> = const { RefCell::new(Vec::new()) };
    /// The last press was a finger's: the native slider's change after it is
    /// the gesture's echo, not a second use.
    static TOUCHED: Cell<bool> = const { Cell::new(false) };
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
        if let Some(c) = control_of(ev).filter(|c| c.gesture.is_none() && !c.field) {
            record(c.id, UsageKind::Click);
        }
    });
    listen("change", |ev| {
        if let Some(c) = control_of(ev).filter(|c| c.gesture.is_none() || !TOUCHED.get()) {
            record(c.id, UsageKind::Change);
        }
    });
    listen("pointerdown", |ev| {
        let Some(pointer) = ev.dyn_ref::<web_sys::PointerEvent>() else {
            return;
        };
        TOUCHED.set(pointer.pointer_type() == "touch");
        // The controls answer to the main button only.
        if pointer.button() != 0 {
            return;
        }
        if let Some(c) = control_of(ev)
            && let Some(gesture) = c.gesture
        {
            let id = pointer.pointer_id();
            PRESSED.with_borrow_mut(|p| {
                p.retain(|(other, _)| *other != id);
                p.push((id, c.element));
            });
            PRESSES.with_borrow_mut(|p| p.pressed(id, c.id, gesture, js_sys::Date::now()));
        }
    });
    listen("pointerup", |ev| {
        if let Some(id) = pointer_id(ev) {
            // Before the control's own release, which ends `active`.
            let taken = lifted(id).is_some_and(|e| e.class_list().contains("active"));
            if let Some(control) = PRESSES.with_borrow_mut(|p| p.released(id, taken)) {
                record(control, UsageKind::Gesture);
            }
        }
    });
    listen("pointercancel", |ev| {
        if let Some(id) = pointer_id(ev) {
            lifted(id);
            PRESSES.with_borrow_mut(|p| p.cancelled(id));
        }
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

fn pointer_id(ev: &web_sys::Event) -> Option<i32> {
    ev.dyn_ref::<web_sys::PointerEvent>()
        .map(web_sys::PointerEvent::pointer_id)
}

/// The element `pointer` went down on; it is no longer down.
fn lifted(pointer: i32) -> Option<web_sys::Element> {
    PRESSED.with_borrow_mut(|p| {
        let at = p.iter().position(|(id, _)| *id == pointer)?;
        Some(p.swap_remove(at).1)
    })
}

struct Control {
    id: String,
    element: web_sys::Element,
    /// Held and dragged, not clicked.
    gesture: Option<Gesture>,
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
        gesture: element
            .get_attribute("data-gesture")
            .and_then(|g| Gesture::of(&g)),
        field: matches!(element.tag_name().as_str(), "INPUT" | "SELECT" | "TEXTAREA"),
        element,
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

/// Sends what waits. `keepalive`: the browser finishes it even when the page
/// is being closed (a beacon would too, but carries no token).
pub fn flush() {
    let token = crate::auth::get_token();
    let now = js_sys::Date::now();
    let events: Vec<UsageEvent> = WAITING
        .take()
        .into_iter()
        .filter(|w| token.is_some() || w.page.is_public())
        .map(|w| UsageEvent {
            age_ms: (now - w.at_ms).max(0.0) as u64,
            page: w.page,
            control: w.control,
            kind: w.kind,
        })
        .collect();
    if events.is_empty() {
        return;
    }
    // Public pages need no token, and an ended one would lose their events.
    let token = token.filter(|_| events.iter().any(|e| !e.page.is_public()));
    if let Ok(request) = request(&events, token.as_deref())
        && let Some(window) = web_sys::window()
    {
        let sent = window.fetch_with_request(&request);
        wasm_bindgen_futures::spawn_local(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(sent).await;
        });
    }
}

fn request(events: &[UsageEvent], token: Option<&str>) -> Result<web_sys::Request, JsValue> {
    let body = serde_json::to_string(events).map_err(|e| JsValue::from(e.to_string()))?;
    let options = web_sys::RequestInit::new();
    options.set_method("POST");
    options.set_body(&body.into());
    js_sys::Reflect::set(&options, &"keepalive".into(), &true.into())?;
    let request = web_sys::Request::new_with_str_and_init(PATH, &options)?;
    request.headers().set("Content-Type", "application/json")?;
    if let Some(token) = token {
        request
            .headers()
            .set("Authorization", &format!("Bearer {token}"))?;
    }
    Ok(request)
}
