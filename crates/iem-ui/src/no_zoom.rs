//! Two fingers on two faders are no zoom of the page (#190).
//!
//! `index.html` (`user-scalable=no`) and `style.css` (`touch-action`) forbid
//! it, and a phone may overrule both: Android with "force enable zoom" (a
//! large system font turns it on), iOS the first. A touch event that the page
//! cancels is what every browser keeps to, so the document cancels each
//! further finger that comes down, and each move of two or more. The further
//! one matters when the first already moves: the browser may have taken its
//! moves for a scroll, and those cannot be cancelled any more. The price is
//! that a further finger's tap is no click (Chrome makes none of it anyway);
//! faders, pan, EQ, limiter and Talk do not live from clicks. Nor does a
//! finger scroll a list while another one rests on the glass.

use crate::components::grip::keep_from_browser;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

/// Installs the listeners for the page's life (once, from `main`).
pub fn install() {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let several = Closure::wrap(Box::new(|ev: web_sys::TouchEvent| {
        if ev.touches().length() > 1 {
            keep_from_browser(&ev);
        }
    }) as Box<dyn FnMut(web_sys::TouchEvent)>);
    let options = web_sys::AddEventListenerOptions::new();
    // A document's touch listeners are passive (cannot cancel) by default.
    options.set_passive(false);
    options.set_capture(true);
    for name in ["touchstart", "touchmove"] {
        let _ = document.add_event_listener_with_callback_and_add_event_listener_options(
            name,
            several.as_ref().unchecked_ref(),
            &options,
        );
    }
    several.forget();
}
