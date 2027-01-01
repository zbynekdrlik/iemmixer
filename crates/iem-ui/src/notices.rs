//! Notifications on the engineer's device (SOS, alarms, a band switch), by
//! `wstack-push` (#207). The engineer's page turns them on by itself: an SOS
//! that reaches nobody has to be somebody's fault, not a forgotten switch.

use std::cell::{Cell, RefCell};

use gloo_net::http::Request;
use leptos::prelude::*;
use wstack_push::Device;
use wstack_push::page::{Bell, Here, Trouble, Why};

thread_local! {
    /// What lives as long as the page is loaded.
    static APP: RefCell<Option<Owner>> = const { RefCell::new(None) };
    static BELL: Cell<Option<Bell>> = const { Cell::new(None) };
    /// Whether an engineer is in, whose device should be on.
    static WANTED: Cell<bool> = const { Cell::new(false) };
}

/// Called once, by the app: the switch outlives the pages, because a logout
/// from any of them turns the device off.
pub fn begin() {
    APP.set(Owner::current());
}

/// An engineer's page opened: the device is turned on if it is off. An
/// iPhone asks only after a press, and then the settings have the key
/// ([`Notices`]).
pub fn open() {
    let Some(bell) = bell() else {
        return;
    };
    WANTED.set(true);
    turn_on(bell);
}

/// The server did not confirm the logout of an engineer, who is still in.
pub fn stay() {
    let Some(bell) = bell() else {
        return;
    };
    WANTED.set(true);
    APP.with_borrow(|app| {
        if let Some(app) = app {
            app.with(|| turn_on(bell));
        }
    });
}

/// Turns it on once, as soon as it is known to be off.
fn turn_on(bell: Bell) {
    Effect::new(move |done: Option<bool>| {
        if done == Some(true) {
            return true;
        }
        match bell.here().get() {
            Here::Looking | Here::Changing => false,
            Here::Off => {
                if WANTED.get() {
                    bell.press();
                }
                true
            }
            Here::On | Here::Cannot(_) => true,
        }
    });
}

/// Before a logout, whoever is in: the next one at this device reads nothing
/// that is for the engineer, also when an engineer's login ended without one.
pub async fn leave() {
    WANTED.set(false);
    if let Some(bell) = bell() {
        bell.leave().await;
    }
}

/// Whether the engineer's device should be on now.
pub fn wanted() -> bool {
    WANTED.get()
}

fn bell() -> Option<Bell> {
    if let Some(bell) = BELL.get() {
        return Some(bell);
    }
    let app = APP.with_borrow(Clone::clone)?;
    let bell = app.with(|| Bell::new("/sw.js", key, keep, forget));
    BELL.set(Some(bell));
    Some(bell)
}

async fn key() -> Option<String> {
    let answer = Request::get("/api/push/vapid-key").send().await.ok()?;
    let told: serde_json::Value = answer.json().await.ok()?;
    Some(told.get("key")?.as_str()?.to_owned())
}

async fn keep(device: Device) -> bool {
    tell("/api/push/subscribe", &device).await
}

async fn forget(endpoint: String) -> bool {
    let told = serde_json::json!({ "endpoint": endpoint });
    tell("/api/push/unsubscribe", &told).await
}

async fn tell(path: &str, what: &impl serde::Serialize) -> bool {
    let Ok(request) = Request::post(path).json(what) else {
        return false;
    };
    request.send().await.is_ok_and(|answer| answer.ok())
}

/// How it stands, in words for the engineer.
fn words(here: Here, trouble: Option<Trouble>) -> &'static str {
    match (here, trouble) {
        (Here::Looking | Here::Changing, _) => "\u{2026}",
        (Here::Cannot(Why::Install), _) => {
            "Add the mixer to the home screen first, and open it there"
        }
        (Here::Cannot(Why::Refused), _) => "Blocked in the browser's settings for this page",
        (Here::Cannot(Why::Unable), _) => "This browser has none",
        (Here::Off, None) => "Off",
        (Here::Off, Some(Trouble::Browser)) => "Off: the browser did not turn them on",
        (Here::Off, Some(Trouble::Server)) => "Off: the mixer did not take this device",
        (Here::On, None) => "On: SOS, alarms and band switches",
        (Here::On, Some(_)) => "On, but the mixer did not confirm it",
    }
}

/// The engineer's row in the settings: how this device stands, and the key
/// that turns it on.
#[component]
pub fn Notices() -> impl IntoView {
    bell().map(|bell| {
        let (here, trouble) = (bell.here(), bell.trouble());
        view! {
            <div class="settings-section" data-testid="notices-section">
                <div class="settings-section-title">"Notifications"</div>
                <div class="settings-row notices-row">
                    <div class="settings-label">
                        <div class="settings-name">"On this device"</div>
                        <div class="settings-desc" data-testid="notices-state">
                            {move || words(here.get(), trouble.get())}
                        </div>
                    </div>
                    <Show when=move || here.get() == Here::Off fallback=|| ()>
                        <button
                            data-control="notices-on"
                            class="settings-action-btn"
                            on:click=move |_| bell.press()
                        >
                            "Turn on"
                        </button>
                    </Show>
                </div>
            </div>
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever reads the row knows whether an SOS comes here, and why not.
    #[test]
    fn only_a_device_that_is_on_says_so() {
        let troubles = [None, Some(Trouble::Browser), Some(Trouble::Server)];
        for trouble in troubles {
            assert!(words(Here::On, trouble).starts_with("On"));
            assert!(words(Here::Off, trouble).starts_with("Off"));
            for why in [Why::Install, Why::Refused, Why::Unable] {
                let said = words(Here::Cannot(why), trouble);
                assert!(!said.starts_with("On") && said.len() > 5, "{said}");
            }
        }
        let said: std::collections::BTreeSet<_> =
            troubles.map(|t| words(Here::Off, t)).into_iter().collect();
        assert_eq!(said.len(), 3, "each trouble has its own words");
        assert_ne!(
            words(Here::On, None),
            words(Here::On, Some(Trouble::Server))
        );
    }
}
