//! Application router

use std::time::Duration;

use gloo_timers::future::sleep;
use iem_core::tunnel::SiteLinks;
use leptos::prelude::*;
use leptos_router::components::{Route, Router, Routes};
use leptos_router::path;
use wasm_bindgen_futures::spawn_local;

use crate::pages::{
    landing::{LandingPage, NetworkError},
    login::LoginPage,
    mixer::MixerPage,
    not_found::NotFoundPage,
};

/// Main application component with routing
#[component]
pub fn App() -> impl IntoView {
    crate::notices::begin();

    // Where the mixer is reachable (site config, GET /api/site); read by the
    // tunnel banner and the reconnect hint. Fetched once per page load, so it
    // is known before the connection can drop.
    let site_links = RwSignal::new(SiteLinks::default());
    provide_context(site_links);
    spawn_local(async move {
        match crate::api::get_site_links().await {
            Ok(links) => {
                let _ = site_links.try_set(links);
            }
            Err(e) => leptos::logging::log!("site links unavailable: {e}"),
        }
    });

    // Who is in, before any page shows: a page decides by it what it opens.
    let (start, set_start) = signal(Start::Asking);
    let ask = move || {
        let _ = set_start.try_set(Start::Asking);
        spawn_local(async move {
            let next = if crate::auth::ask().await {
                Start::Known
            } else {
                Start::NoServer
            };
            // An earlier question may have been answered meanwhile.
            if start.try_get_untracked() != Some(Start::Known) {
                let _ = set_start.try_set(next);
            }
        });
        // An answer that comes later still counts.
        spawn_local(async move {
            sleep(ASK_WITHIN).await;
            // Written only then: any write shows the page anew.
            if start.try_get_untracked() == Some(Start::Asking) {
                let _ = set_start.try_set(Start::NoServer);
            }
        });
    };
    ask();

    move || match start.get() {
        Start::Asking => view! {
            <div class="loading"><div class="spinner"></div></div>
        }
        .into_any(),
        Start::NoServer => view! {
            <NetworkError error="NETWORK_TIMEOUT".to_string() on_retry=move |()| ask() />
        }
        .into_any(),
        Start::Known => view! { <Pages /> }.into_any(),
    }
}

/// What the page knows of who is in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Asking,
    NoServer,
    Known,
}

const ASK_WITHIN: Duration = Duration::from_secs(5);

#[component]
fn Pages() -> impl IntoView {
    view! {
        <Router>
            <Routes fallback=|| view! { <NotFoundPage /> }>
                <Route path=path!("/") view=LandingPage />
                <Route path=path!("/login") view=LoginPage />
                <Route path=path!("/:member") view=MixerPage />
            </Routes>
        </Router>
    }
}
