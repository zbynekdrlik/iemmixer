//! The engineer's Listen button: hears a mix in the browser over `/ws/audio`.
//!
//! The player, its limiter and the rules of when it plays are wstack's
//! (`wstack_listen`). Ours is what `/ws/audio` says (`ListenStart` with whose
//! mix, `AudioStatus`), the boost of the settings, and the button.

use std::future::poll_fn;
use std::time::Duration;

use futures_channel::oneshot;
use futures_util::future::{Either, select};
use futures_util::{SinkExt, StreamExt};
use gloo_net::websocket::{Message, State, WebSocketError, futures::WebSocket};
use gloo_timers::future::TimeoutFuture;
use iem_core::{ClientMsg, ServerMsg};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wstack_listen::play::{self, Stats};
use wstack_listen::rules::{AGAIN_MS, Act, Can, Listen, OPENING_MS, Phase, SILENT_MS};

use crate::components::settings_modal::UserSettings;

/// A sound that is away for less is not told (reaperiem#186): most losses of
/// a connection are over by then.
const TOLD_AFTER_MS: f64 = 3000.0;
/// How often the button looks how the playing goes.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// The server's close code of a login that is over (`mixer_ws::CLOSE_SIGNED_OUT`).
const SIGNED_OUT: u16 = 4004;

/// The listen boost of the settings, in dB; it holds for the next listening too.
pub fn set_listen_gain(db: f32) {
    play::set_gain(linear(db));
}

fn linear(db: f32) -> f64 {
    10f64.powf(f64::from(db) / 20.0)
}

/// What the button shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    Idle,
    Connecting,
    Listening,
    Reconnecting,
    NoSource,
    /// The browser stopped the sound (a call, a locked screen) until a touch.
    Stopped,
    /// The player cannot play, as when the server was updated under the open page.
    Fault,
    Unsupported,
}

/// The look of `phase`: `heard` whether there was a sound since the press,
/// `quiet_ms` the time since the newest packet, or since the press.
fn look_of(phase: &Phase, heard: bool, quiet_ms: f64) -> Look {
    match phase {
        Phase::Off | Phase::Ended(_) | Phase::NoServer => Look::Idle,
        Phase::TooOld | Phase::NotSecure | Phase::NotPlayable => Look::Unsupported,
        // Playing too: its server may be there and hold the packets back, as
        // while the way to this page is full.
        Phase::Opening | Phase::Lost | Phase::Playing if quiet_ms >= TOLD_AFTER_MS => {
            Look::Reconnecting
        }
        Phase::Opening | Phase::Lost if !heard => Look::Connecting,
        Phase::Opening | Phase::Lost | Phase::Playing => Look::Listening,
        Phase::Silent(_) => Look::NoSource,
        Phase::Stopped => Look::Stopped,
        Phase::Fault => Look::Fault,
    }
}

/// What a press of the button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    /// Begins, or ends.
    Toggle,
    /// Ends and begins: there is no sound, and whoever presses wants one. A
    /// new `ListenStart` can get what the last one did not.
    Anew,
    /// Loads the page: the player's limiter has another address in each version.
    Reload,
    /// Nothing: what was asked for came while the finger was down.
    Done,
}

/// What a press does in `phase`; `seen` is what the button showed when the
/// finger came down. A touch alone can bring the sound back before its click
/// is there, and that click must not end it.
fn press_of(phase: &Phase, seen: Option<Look>) -> Press {
    match phase {
        Phase::Silent(_) | Phase::Stopped => Press::Anew,
        Phase::Fault => Press::Reload,
        Phase::Opening | Phase::Playing | Phase::Lost
            if matches!(seen, Some(Look::NoSource | Look::Stopped)) =>
        {
            Press::Done
        }
        _ => Press::Toggle,
    }
}

/// What a text of the server says to the button.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Said {
    /// There is nothing to hear.
    NoSource,
    /// Whose mix it is.
    Target(String),
    /// Nothing new: it is there (an empty text every second), or a burst of
    /// the live gate's probe begins.
    Nothing,
}

fn said(text: &str) -> Said {
    match serde_json::from_str(text) {
        Ok(ServerMsg::AudioStatus { status, .. }) if status == "no_source" => Said::NoSource,
        Ok(ServerMsg::AudioStatus {
            target: Some(target),
            ..
        }) => Said::Target(target),
        _ => Said::Nothing,
    }
}

/// How well it plays, as the stats' CSS class.
fn quality(stats: &Stats) -> &'static str {
    let rate = f64::from(stats.dropouts) / f64::from(stats.packets.max(1));
    if stats.since.is_some_and(|ms| ms > 2000.0) || rate > 0.05 {
        "poor"
    } else if rate > 0.01 {
        "degraded"
    } else {
        "good"
    }
}

/// "🔊", and whose mix it is unless it is the engineer's own.
fn listening_text(target: &str) -> String {
    let mut name = target.chars();
    match name.next() {
        Some(first) if target != "engineer" => {
            let name: String = first.to_uppercase().chain(name).collect();
            format!("\u{1F50A} {name}")
        }
        _ => "\u{1F50A}".to_string(),
    }
}

fn address() -> Option<String> {
    let page = window().location();
    let scheme = match page.protocol().ok()?.as_str() {
        "https:" => "wss",
        _ => "ws",
    };
    Some(format!("{scheme}://{}/ws/audio", page.host().ok()?))
}

/// Tells the server `cmd`. A connection that is over is told nothing: the
/// browser would only complain, and what ended it is read next.
async fn tell(socket: &mut WebSocket, cmd: &ClientMsg) {
    if matches!(socket.state(), State::Open) {
        let text = serde_json::to_string(cmd).unwrap_or_default();
        let _ = socket.send(Message::Text(text)).await;
    }
}

/// How a connection ended.
enum Over {
    /// The page ended it.
    Asked,
    /// The server did: the login is over.
    SignedOut,
    Lost,
}

/// One button's listening. Everything here may outlive the button by a
/// moment, so every signal is touched with `try_` only (reaperiem#153).
#[derive(Clone, Copy)]
struct Hearing {
    /// Whose mix.
    member: StoredValue<String>,
    rules: RwSignal<Listen>,
    /// Ends the open connection.
    line: StoredValue<Option<oneshot::Sender<()>>>,
    /// When the newest packet came, or the button was pressed.
    fed: StoredValue<f64>,
    heard: StoredValue<bool>,
    target: RwSignal<String>,
    look: RwSignal<Look>,
    /// The look when the finger came down.
    seen: StoredValue<Option<Look>>,
    stats: RwSignal<Option<Stats>>,
}

impl Hearing {
    fn new(member: String) -> Self {
        // A browser without WebCodecs, or a page without https.
        let look = match play::can() {
            Can::Play => Look::Idle,
            Can::NotSecure | Can::TooOld => Look::Unsupported,
        };
        Self {
            member: StoredValue::new(member),
            rules: RwSignal::default(),
            line: StoredValue::new(None),
            fed: StoredValue::new(0.0),
            heard: StoredValue::new(false),
            target: RwSignal::default(),
            look: RwSignal::new(look),
            seen: StoredValue::new(None),
            stats: RwSignal::new(None),
        }
    }

    /// Changes the rules, and tells the console when it stands otherwise.
    /// Fifty packets come in a second: the button is drawn anew only for a change.
    fn change<T>(self, change: impl FnOnce(&mut Listen) -> T) -> Option<T> {
        let done = self.rules.try_maybe_update(|rules| {
            let before = rules.clone();
            let done = change(rules);
            if rules.phase() != before.phase() {
                let line = format!("[listen] {:?} -> {:?}", before.phase(), rules.phase());
                web_sys::console::log_1(&line.into());
            }
            (*rules != before, done)
        });
        self.show();
        done
    }

    fn show(self) {
        let quiet = js_sys::Date::now() - self.fed.try_get_value().unwrap_or_default();
        let heard = self.heard.try_get_value().unwrap_or_default();
        let look = self
            .rules
            .try_with_untracked(|rules| look_of(rules.phase(), heard, quiet));
        self.look.try_maybe_update(|shown| {
            let look = look
                .filter(|_| *shown != Look::Unsupported)
                .unwrap_or(*shown);
            (std::mem::replace(shown, look) != look, ())
        });
    }

    /// `is_touch`: a pointer did it, and not the keyboard.
    fn press(self, is_touch: bool) {
        let seen = self.seen.try_update_value(Option::take).flatten();
        let seen = seen.filter(|_| is_touch);
        let press = self
            .rules
            .try_with_untracked(|rules| press_of(rules.phase(), seen));
        match press {
            Some(Press::Toggle) => self.toggle(),
            Some(Press::Anew) => {
                self.toggle();
                self.toggle();
            }
            Some(Press::Reload) => {
                let _ = window().location().reload();
            }
            Some(Press::Done) | None => {}
        }
    }

    fn toggle(self) {
        self.fed.try_set_value(js_sys::Date::now());
        self.heard.try_set_value(false);
        set_listen_gain(UserSettings::load("engineer").listen_boost_db);
        let acts = self.change(|rules| {
            let acts = rules.press(play::can());
            // A server that is not there yet, during an update for example,
            // is waited for like one that is gone: never given up.
            if rules.is_on() {
                rules.opened();
            }
            acts
        });
        self.act(acts.unwrap_or_default());
    }

    fn act(self, acts: Vec<Act>) {
        for act in acts {
            match act {
                Act::Play => play::start(),
                Act::Silence => {
                    play::stop();
                    self.stats.try_set(None);
                }
                Act::Open => self.open(),
                Act::OpenAgain(turn) => spawn_local(async move {
                    TimeoutFuture::new(AGAIN_MS).await;
                    let due = self.rules.try_with_untracked(|rules| rules.is_due(turn));
                    if due.unwrap_or_default() {
                        self.open();
                    }
                }),
                Act::Close => self.close(),
            }
        }
    }

    fn close(self) {
        if let Some(Some(line)) = self.line.try_update_value(Option::take) {
            let _ = line.send(());
        }
    }

    /// The button goes away, and with it its signals: none is touched, since
    /// what draws from one would run once more without it.
    fn leave(self) {
        self.close();
        play::stop();
    }

    fn open(self) {
        let (line, end) = oneshot::channel();
        self.line.try_set_value(Some(line));
        spawn_local(async move {
            let acts = match self.follow(end).await {
                Over::Asked => None,
                Over::SignedOut => self.change(|rules| rules.ended("signed out".into())),
                Over::Lost => self.change(Listen::closed),
            };
            self.act(acts.unwrap_or_default());
        });
    }

    /// One connection, from its opening to its end.
    async fn follow(self, mut end: oneshot::Receiver<()>) -> Over {
        let Some(member_id) = self.member.try_get_value() else {
            return Over::Asked;
        };
        // Ended before it began, as by two presses at once.
        if !matches!(end.try_recv(), Ok(None)) {
            return Over::Asked;
        }
        let Some(Ok(mut socket)) = address().map(|address| WebSocket::open(&address)) else {
            return Over::Lost;
        };
        // Until it is open, or failed. An end waits for that too: a browser
        // complains about a connection that is closed while it is made.
        let ready = poll_fn(|cx| socket.poll_ready_unpin(cx));
        let is_late = matches!(
            select(ready, TimeoutFuture::new(OPENING_MS)).await,
            Either::Right(_)
        );
        if !matches!(end.try_recv(), Ok(None)) {
            return Over::Asked;
        }
        if is_late {
            return Over::Lost;
        }
        tell(&mut socket, &ClientMsg::ListenStart { member_id }).await;
        let mut most = OPENING_MS;
        loop {
            let next = select(select(socket.next(), &mut end), TimeoutFuture::new(most)).await;
            let message = match next {
                Either::Left((Either::Left((Some(Ok(message)), _)), _)) => message,
                Either::Left((Either::Left((Some(Err(why)), _)), _)) => {
                    return match why {
                        WebSocketError::ConnectionClose(close) if close.code == SIGNED_OUT => {
                            Over::SignedOut
                        }
                        _ => Over::Lost,
                    };
                }
                Either::Left((Either::Right(_), _)) => {
                    tell(&mut socket, &ClientMsg::ListenStop).await;
                    return Over::Asked;
                }
                // The connection's end, or a silence: a browser is not always
                // told that a connection is dead.
                _ => return Over::Lost,
            };
            most = SILENT_MS;
            self.take(message);
        }
    }

    fn take(self, message: Message) {
        match message {
            Message::Bytes(packet) => {
                play::feed(&packet);
                self.fed.try_set_value(js_sys::Date::now());
                let acts = self.change(|rules| {
                    rules.opened();
                    let acts = rules.packet(play::player());
                    if *rules.phase() == Phase::Playing {
                        self.heard.try_set_value(true);
                    }
                    acts
                });
                self.act(acts.unwrap_or_default());
            }
            Message::Text(text) => {
                let said = said(&text);
                if let Said::Target(target) = &said {
                    self.target.try_set(target.clone());
                }
                self.change(|rules| {
                    rules.opened();
                    if said == Said::NoSource {
                        rules.told("no source".into());
                    }
                });
            }
        }
    }
}

/// The Listen button. `member_id`: whose mix (`"engineer"`: the engineer's own).
#[component]
pub fn ListenButton(member_id: String) -> impl IntoView {
    let hearing = Hearing::new(member_id);
    let tick = move || {
        // Nothing while it is off: then nobody draws it.
        if let Some(stats) = play::stats() {
            hearing.stats.try_set(Some(stats));
        }
        hearing.show();
    };
    let looks = set_interval_with_handle(tick, LOOK_EVERY).ok();
    // A browser that stopped the sound (a call, a locked screen, a page in
    // the background) may let it go on when the page is seen or touched.
    let touches = ["visibilitychange", "pointerup"]
        .map(|event| window_event_listener_untyped(event, |_| play::resume()));
    let down = window_event_listener(leptos::ev::pointerdown, move |_| {
        hearing.seen.try_set_value(hearing.look.try_get_untracked());
    });
    on_cleanup(move || {
        if let Some(looks) = looks {
            looks.clear();
        }
        for touch in touches {
            touch.remove();
        }
        down.remove();
        hearing.leave();
    });

    // A change of the last moment may draw the button after its signals went.
    let look = move || hearing.look.try_get().unwrap_or(Look::Idle);
    let class = move || {
        let look = match look() {
            Look::Idle => "",
            Look::Connecting => " connecting",
            Look::Listening => " listening",
            Look::Reconnecting => " reconnecting",
            Look::NoSource => " no-source",
            Look::Stopped => " stopped",
            Look::Fault => " fault",
            Look::Unsupported => " unsupported",
        };
        format!("toolbar-btn toolbar-btn-listen{look}")
    };
    let text = move || match look() {
        Look::Idle => "\u{1F50A} Listen".to_string(),
        Look::Connecting => "\u{1F50A} Connecting...".to_string(),
        Look::Listening => listening_text(&hearing.target.try_get().unwrap_or_default()),
        Look::Reconnecting => "\u{1F50A} Reconnecting...".to_string(),
        Look::NoSource => "\u{1F50A} No Source".to_string(),
        Look::Stopped => "\u{1F507} Tap to Hear".to_string(),
        Look::Fault => "\u{1F507} Reload Page".to_string(),
        Look::Unsupported => "\u{1F507} Unsupported".to_string(),
    };
    let stats_class = move || {
        let stats = hearing.stats.try_get().flatten();
        let quality = stats.as_ref().map_or("good", quality);
        format!("stream-stats {quality}")
    };
    let stats_text = move || {
        let now = hearing.stats.try_get().flatten();
        let (dropouts, store) = now.map_or((0, 0.0), |now| (now.dropouts, now.store));
        format!("{dropouts} drops | buf {store:.0}ms")
    };

    view! {
        <button
            data-control="listen"
            class=class
            on:click=move |click| hearing.press(click.detail() > 0)
            disabled=move || look() == Look::Unsupported
        >
            {text}
            <Show when=move || look() == Look::Listening>
                <span class=stats_class data-testid="stream-stats">
                    {stats_text}
                </span>
            </Show>
        </button>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_button_shows_where_the_listening_stands() {
        for (phase, look) in [
            (Phase::Off, Look::Idle),
            (Phase::Ended("signed out".into()), Look::Idle),
            (Phase::NoServer, Look::Idle),
            (Phase::TooOld, Look::Unsupported),
            (Phase::NotSecure, Look::Unsupported),
            (Phase::NotPlayable, Look::Unsupported),
            (Phase::Silent("no source".into()), Look::NoSource),
            (Phase::Stopped, Look::Stopped),
            (Phase::Fault, Look::Fault),
        ] {
            for quiet in [0.0, TOLD_AFTER_MS] {
                assert_eq!(look_of(&phase, true, quiet), look, "{phase:?} {quiet}");
            }
        }
    }

    /// reaperiem#186: a short loss is not shown.
    #[test]
    fn a_lost_connection_is_told_after_three_seconds_without_a_sound() {
        assert_eq!(look_of(&Phase::Playing, false, 2_999.0), Look::Listening);
        for phase in [Phase::Opening, Phase::Lost, Phase::Playing] {
            assert_eq!(look_of(&phase, true, 0.0), Look::Listening);
            assert_eq!(look_of(&phase, true, 2_999.0), Look::Listening);
            assert_eq!(look_of(&phase, true, 3_000.0), Look::Reconnecting);
        }
        for phase in [Phase::Opening, Phase::Lost] {
            assert_eq!(look_of(&phase, false, 2_999.0), Look::Connecting);
            assert_eq!(look_of(&phase, false, 3_000.0), Look::Reconnecting);
        }
    }

    #[test]
    fn a_press_without_a_sound_begins_anew_and_else_ends() {
        for seen in [
            None,
            Some(Look::Stopped),
            Some(Look::NoSource),
            Some(Look::Listening),
        ] {
            let silent = Phase::Silent("no source".into());
            assert_eq!(press_of(&silent, seen), Press::Anew);
            assert_eq!(press_of(&Phase::Stopped, seen), Press::Anew);
            assert_eq!(press_of(&Phase::Fault, seen), Press::Reload);
            assert_eq!(press_of(&Phase::Off, seen), Press::Toggle);
        }
        for phase in [Phase::Opening, Phase::Playing, Phase::Lost] {
            for seen in [None, Some(Look::Listening), Some(Look::Reconnecting)] {
                assert_eq!(press_of(&phase, seen), Press::Toggle, "{phase:?}");
            }
        }
    }

    /// A touch is `pointerup` first, which brings a stopped sound back, and
    /// then the click.
    #[test]
    fn a_press_never_ends_the_sound_it_brought_back() {
        for phase in [Phase::Opening, Phase::Playing, Phase::Lost] {
            for seen in [Look::Stopped, Look::NoSource] {
                assert_eq!(press_of(&phase, Some(seen)), Press::Done, "{phase:?}");
            }
        }
    }

    #[test]
    fn what_the_server_says() {
        let status = |status: &str, target: Option<&str>| {
            let target = target.map(str::to_string);
            let status = status.to_string();
            said(&serde_json::to_string(&ServerMsg::AudioStatus { status, target }).unwrap())
        };
        assert_eq!(status("no_source", None), Said::NoSource);
        assert_eq!(
            status("listening", Some("member1")),
            Said::Target("member1".into())
        );
        assert_eq!(status("stopped", None), Said::Nothing);
        assert_eq!(status("buffering", None), Said::Nothing);
        assert_eq!(said(""), Said::Nothing, "every second: it is there");
        assert_eq!(said("not json"), Said::Nothing);
    }

    #[test]
    fn the_boost_is_in_decibels() {
        assert_eq!(linear(0.0), 1.0);
        assert!((linear(20.0) - 10.0).abs() < 1e-9);
        assert!((linear(24.0) - 15.849).abs() < 1e-3);
    }

    #[test]
    fn the_quality_follows_the_dropouts_and_a_silence() {
        let stats = |dropouts, since| Stats {
            packets: 1000,
            played: 1000,
            dropouts,
            store: 80.0,
            ahead: 60.0,
            since,
            level: -20.0,
            gain: 1.0,
            error: None,
        };
        assert_eq!(quality(&stats(0, Some(20.0))), "good");
        assert_eq!(quality(&stats(10, Some(2_000.0))), "good");
        assert_eq!(quality(&stats(11, Some(20.0))), "degraded");
        assert_eq!(quality(&stats(50, Some(20.0))), "degraded");
        assert_eq!(quality(&stats(51, Some(20.0))), "poor");
        assert_eq!(quality(&stats(0, Some(2_001.0))), "poor");
        let first = Stats {
            packets: 0,
            ..stats(0, None)
        };
        assert_eq!(quality(&first), "good");
    }

    #[test]
    fn the_button_names_another_ones_mix() {
        assert_eq!(listening_text(""), "\u{1F50A}");
        assert_eq!(listening_text("engineer"), "\u{1F50A}");
        assert_eq!(listening_text("member8"), "\u{1F50A} Member8");
    }
}
