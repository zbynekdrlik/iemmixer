//! Who is in. The login is a cookie that no program of the page can read
//! (#189), so the page asks the server once when it starts ([`ask`]) and
//! remembers the answer while it is open.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use gloo_storage::{LocalStorage, Storage};
use gloo_timers::future::sleep;
use wstack_login::page;

use crate::handshake::{self, Decision};

/// Where a page of before kept its token. It opens nothing any more.
const OLD_TOKEN: &str = "iem_token";

const ENGINEER: &str = "engineer";

/// How long a logout waits for what goes before it. Without a service
/// worker the push part never ends.
const LOGOUT_WAITS: Duration = Duration::from_secs(3);

/// Whoever is logged in in this browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub member: String,
    pub engineer: bool,
}

impl Session {
    fn of(name: String) -> Self {
        Self {
            engineer: name == ENGINEER,
            member: name,
        }
    }

    /// Whether the mixer page `page` is theirs to open.
    fn opens(&self, page: &str) -> bool {
        self.engineer || self.member == page
    }
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    static CHANGING: Cell<bool> = const { Cell::new(false) };
}

/// Who is in, as far as the page knows.
pub fn session() -> Option<Session> {
    SESSION.with_borrow(Clone::clone)
}

/// Whether whoever is in may open the mixer page `page`.
pub fn opens(page: &str) -> bool {
    SESSION.with_borrow(|s| s.as_ref().is_some_and(|s| s.opens(page)))
}

/// `name` is in, or nobody.
pub fn set(name: Option<String>) {
    SESSION.set(name.map(Session::of));
}

/// Asks the server who is in, and remembers it: whether it answered.
pub async fn ask() -> bool {
    if let Ok(name) = page::who().await {
        set(name);
        return true;
    }
    if is_older_server().await {
        let now = js_sys::Date::now();
        if handshake::on_missing_hello(now, handshake::last_reload()) == Decision::Reload {
            handshake::reload(now, "a server of before #189");
            // The page goes.
            std::future::pending::<()>().await;
        }
    }
    false
}

/// Whether a server of before #189 is there again (`deploy.sh --back`): it
/// answers the question with the page itself. That page can log in there.
async fn is_older_server() -> bool {
    let answer = gloo_net::http::Request::get(wstack_login::SESSION).send();
    answer.await.is_ok_and(|a| {
        let kind = a.headers().get("content-type").unwrap_or_default();
        a.ok() && kind.starts_with("text/html")
    })
}

/// Where whoever may not open the mixer page `page` logs in.
pub fn login_url(page: &str) -> String {
    if page.is_empty() {
        "/".into()
    } else {
        format!("/login?member={page}&next=/{page}")
    }
}

/// Removes the token that a page of before left in this browser.
pub fn drop_old_token() {
    LocalStorage::delete(OLD_TOKEN);
}

/// Held while this page ends its own login, by a new PIN or a logout: the
/// server closes the sockets before its answer says what comes after it.
pub struct Changing;

impl Changing {
    pub fn start() -> Self {
        CHANGING.set(true);
        Self
    }
}

impl Drop for Changing {
    fn drop(&mut self) {
        CHANGING.set(false);
    }
}

/// The server ended the login of the page `page`: whether another one that
/// opens it is there (this page has just changed its own PIN, or somebody
/// logged in in another tab). Asks until the server answers.
pub async fn ended(page: &str) -> bool {
    set(None);
    while CHANGING.get() {
        sleep(Duration::from_millis(100)).await;
    }
    while !ask().await {
        sleep(Duration::from_secs(2)).await;
    }
    opens(page)
}

/// Logs out: whether the server did it. The push subscription and the usage
/// log go first, because they need the login. Whoever calls it leaves the
/// page at once; an ended socket would lead to the login ([`ended`]).
pub async fn log_out() -> bool {
    let _changing = Changing::start();
    let before = async {
        crate::pages::mixer::push::unsubscribe_from_push().await;
        crate::usage::flushed().await;
    };
    within(LOGOUT_WAITS, before).await;
    let out = page::leave().await;
    if out {
        set(None);
    }
    out
}

/// Waits for `work`, but no longer than `longest`; it goes on after that.
async fn within(longest: Duration, work: impl Future<Output = ()> + 'static) {
    let promise = |f: std::pin::Pin<Box<dyn Future<Output = ()>>>| {
        wasm_bindgen_futures::future_to_promise(async move {
            f.await;
            Ok(wasm_bindgen::JsValue::UNDEFINED)
        })
    };
    let both = js_sys::Array::of2(&promise(Box::pin(work)), &promise(Box::pin(sleep(longest))));
    let _ = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::race(&both)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_opens_to_its_member_and_to_the_engineer() {
        assert!(!opens("member1"), "nobody is in");
        set(Some("member1".into()));
        assert_eq!(session().unwrap().member, "member1");
        assert!(opens("member1") && !opens("member2") && !opens("engineer") && !opens(""));
        set(Some("engineer".into()));
        assert!(session().unwrap().engineer);
        assert!(opens("engineer") && opens("member2"));
        set(None);
        assert!(session().is_none() && !opens("member1"));
    }

    #[test]
    fn the_login_leads_back_to_the_page() {
        assert_eq!(login_url("member1"), "/login?member=member1&next=/member1");
        assert_eq!(login_url(""), "/");
    }

    #[test]
    fn a_pin_change_is_over_when_its_guard_goes() {
        let changing = Changing::start();
        assert!(CHANGING.get());
        drop(changing);
        assert!(!CHANGING.get());
    }
}
