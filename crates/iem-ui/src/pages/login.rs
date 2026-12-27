//! The login page: whose PIN, and where to after it. The page itself is
//! wstack's `PinPage` (#189), the same in every application of ours.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_query_map};
use wstack_look::Key;
use wstack_look::page::PinPage;

use crate::api;

/// Every PIN is so long, and is tried with its last digit.
const DIGITS: usize = 4;

#[component]
pub fn LoginPage() -> impl IntoView {
    let query = use_query_map();
    let navigate = use_navigate();
    let back = navigate.clone();

    let pin_page = move || {
        let (member, next) =
            query.with(|q| (q.get("member").unwrap_or_default(), way_on(q.get("next"))));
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
            <PinPage name="IEM Mixer" under version=iem_core::version_label() digits=DIGITS enter mark />
        }
    };

    view! {
        {pin_page}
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

/// The id of a key in the usage log (#150): every digit has the same one, or
/// the log would hold the PIN.
fn mark(key: Key) -> (&'static str, String) {
    let id = match key {
        Key::Clear => "pin-clear",
        Key::Back => "pin-backspace",
        _ => "pin-digit",
    };
    ("data-control", id.into())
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
        let is = |key: Key, id: &str| assert_eq!(mark(key), ("data-control", id.into()));
        ('0'..='9').for_each(|digit| is(Key::Digit(digit), "pin-digit"));
        is(Key::Clear, "pin-clear");
        is(Key::Back, "pin-backspace");
    }
}
