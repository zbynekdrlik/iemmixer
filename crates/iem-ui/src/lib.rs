//! IEM Mixer WASM Frontend
//!
//! Leptos CSR application for controlling in-ear monitor mixes.

pub mod api;
pub mod auth;
pub mod components;
pub mod handshake;
pub mod lifecycle;
pub mod no_zoom;
pub mod pages;
pub mod router;
pub mod usage;

use wasm_bindgen::prelude::*;

/// Main entry point for WASM
#[wasm_bindgen(start)]
pub fn main() {
    // Install panic hook with overlay + server reporting (reaperiem#153)
    lifecycle::install_panic_hook();

    // Which controls are used (#150)
    usage::install();

    // Two fingers on two faders do not zoom the page (#190)
    no_zoom::install();

    auth::drop_old_token();

    // The colours and the letters of our applications (#199); style.css has the rest
    wstack_look::page::look();

    // Mount the app
    leptos::mount::mount_to_body(router::App);

    // Remove pre-WASM loading shell now that Leptos has mounted
    if let Some(shell) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("app-shell"))
    {
        shell.remove();
    }
}
