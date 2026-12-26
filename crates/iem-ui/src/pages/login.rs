//! The login page: whose PIN, and where to after it. The page itself is
//! wstack's `PinPage` (#189), the same in every application of ours.

use std::cell::OnceCell;

use leptos::html::Div;
use leptos::prelude::*;
use leptos_router::hooks::{use_location, use_navigate, use_query_map};
use wasm_bindgen::{JsCast, JsValue};
use wstack_look::page::{PinPage, look};

use crate::api;

/// Every PIN is so long, and is tried with its last digit.
const DIGITS: usize = 4;

#[component]
pub fn LoginPage() -> impl IntoView {
    wear_look(true);
    on_cleanup(|| wear_look(false));

    let query = use_query_map();
    let path = use_location().pathname;
    // Whose PIN, and where to. Leaving changes the address before the page
    // goes: what was asked for stays until then.
    let asked = Memo::new(move |before: Option<&(String, String)>| match before {
        Some(before) if path.get() != "/login" => before.clone(),
        _ => query.with(|q| (q.get("member").unwrap_or_default(), way_on(q.get("next")))),
    });
    let navigate = use_navigate();
    let back = navigate.clone();

    let pin_page = move || {
        let (member, next) = asked.get();
        let under = if member.is_empty() {
            "Enter your PIN".to_string()
        } else {
            format!("PIN for {member}")
        };
        let navigate = navigate.clone();
        let enter = move |pin: String| {
            let (member, next, navigate) = (member.clone(), next.clone(), navigate.clone());
            async move {
                let refused = api::login(&member, &pin).await;
                if refused.is_none() {
                    navigate(&next, Default::default());
                }
                refused
            }
        };
        view! {
            <PinPage name="IEM Mixer" under version=iem_core::version_label() digits=DIGITS enter />
        }
    };

    let page = NodeRef::<Div>::new();
    Effect::new(move |_| {
        if let Some(page) = page.get() {
            name_keys(&page);
        }
    });

    view! {
        <div node_ref=page>{pin_page}</div>
        <button
            data-control="login-back"
            class="ws-key login-back"
            aria-label="To the members"
            on:click=move |_| back("/", Default::default())
        >
            "\u{2190}"
        </button>
    }
}

/// Where the login leads: a page of ours, or the tiles. `next` stands in a
/// link that anybody can make, and the router follows one to another site,
/// also one that runs a script.
fn way_on(next: Option<String>) -> String {
    next.filter(|to| {
        to.starts_with('/')
            && !to.contains("//")
            && !to.contains(|c: char| c == '\\' || c.is_control())
    })
    .unwrap_or_else(|| "/".into())
}

/// wstack's look is one for a whole page: the letters of its `body`, every
/// `button` and `input`. The other pages have a look of their own, so it is
/// there only as long as the login is.
fn wear_look(is_on: bool) {
    thread_local! {
        static SHEET: OnceCell<Option<web_sys::CssStyleSheet>> = const { OnceCell::new() };
    }
    SHEET.with(|sheet| {
        let sheet = sheet.get_or_init(|| {
            look();
            // It puts its sheet after all others. An older browser knows no
            // such list, and shows the page without the look.
            let sheets: js_sys::Array = JsValue::from(document().adopted_style_sheets())
                .dyn_into()
                .ok()?;
            sheets.iter().last()?.dyn_into().ok()
        });
        if let Some(sheet) = sheet {
            sheet.set_disabled(!is_on);
        }
    });
}

/// Gives wstack's keys their ids in the usage log (#150).
fn name_keys(page: &web_sys::Element) {
    let Ok(keys) = page.query_selector_all("[role=group] button") else {
        return;
    };
    for key in (0..keys.length()).filter_map(|n| keys.get(n)) {
        if let Ok(key) = key.dyn_into::<web_sys::Element>() {
            let id = key_id(key.get_attribute("aria-label").as_deref());
            let _ = key.set_attribute("data-control", id);
        }
    }
}

/// The id of the key that a reader calls `called`; a digit has no such name.
fn key_id(called: Option<&str>) -> &'static str {
    match called {
        Some("Clear") => "pin-clear",
        Some("Back") => "pin-backspace",
        _ => "pin-digit",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_leads_only_to_a_page_of_ours() {
        let to = |next: &str| way_on(Some(next.into()));
        assert_eq!(way_on(None), "/");
        for ours in ["/", "/member1", "/unknown-route-12345", "/member1?a=b"] {
            assert_eq!(to(ours), ours);
        }
        for other in [
            "",
            "member1",
            "https://example.org/",
            "//example.org",
            "/\\example.org",
            "/\t/example.org",
            "/.//example.org",
            "javascript://%0aalert(1)",
        ] {
            assert_eq!(to(other), "/", "{other:?}");
        }
    }

    #[test]
    fn every_digit_is_one_control() {
        assert_eq!(key_id(None), "pin-digit");
        assert_eq!(key_id(Some("Clear")), "pin-clear");
        assert_eq!(key_id(Some("Back")), "pin-backspace");
    }
}
