//! `/ws/audio` — Listen (F15, F17; X3, X4): the engineer listens to their
//! own mix (the engine's tap after the limiter, slot 0) or one other mix
//! (after its mute, through the listen limiter, slot 1) as binary Opus
//! frames; the wire format is the predecessor's. `ListenStart{member_id}`
//! starts the engine's tap; the last listener of a mix leaving stops it; a
//! second different mix while one is heard gets `no_source`. An engine that is
//! away (a restart, a deploy) is asked again every second until it is back.
//!
//! What keeps a listener from hearing it later and later, or from holding a
//! mix for good, is wstack's (`wstack_listen::send`): the newest frames for
//! one that is slow, a bounded send, a ping a second and, for the page, a
//! text a second: why there is no sound, or an empty one ("still here").
//!
//! The listen probe (#10): a session opened with `&hil=1` (engineer-only
//! like every `/ws/audio` socket) also takes its slot's probe channel and,
//! while probe frames come, sends them in place of the slot's own (silent)
//! frames (`probe_gate`), telling the socket `AudioStatus` `probe` at a
//! burst's first frame and `listening` after its last. Any other session
//! never holds a probe receiver (`feeds`), whatever mix it hears.

pub mod probe_gate;

use std::time::Duration;

use axum::{
    Json,
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use bytes::Bytes;
use iem_core::{ApiError, ClientMsg, ServerMsg};
use iem_engine_proto::{Cmd, ErrCode, MixId};
use tokio::sync::broadcast;
use tokio::time::Instant;
use wstack_listen::send::{Beat, Line, newest, within};

use crate::AppState;
use crate::engine::client::EngineError;
use crate::engine::media::MediaLink;
use crate::login;
use crate::mixer_ws::WsQuery;
use crate::ws_alive;
use probe_gate::{Pass, ProbeGate};

type Reject = (StatusCode, Json<ApiError>);

/// A started listen without a frame for this long has nothing to hear.
const NO_SOUND: Duration = Duration::from_secs(5);
/// How long the engine may take when it is asked again: the session says
/// nothing meanwhile, and the page takes 3 s of that for a dead connection.
const ASK_WITHIN: Duration = Duration::from_millis(500);

pub async fn ws_audio(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Query(query): Query<WsQuery>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, Reject> {
    let viewer = login::viewer(&state, &headers)?;
    if !viewer.engineer {
        tracing::warn!(sub = %viewer.sub, "Audio WS denied: not engineer");
        return Err((
            StatusCode::FORBIDDEN,
            Json(ApiError::new(
                "FORBIDDEN",
                "Audio streaming is engineer-only",
            )),
        ));
    }
    let hil = asks_for_probe(&query);
    Ok(ws.on_upgrade(move |socket| session(socket, state, headers, viewer, hil)))
}

/// `&hil=1`: the session also takes its slot's listen probe. Any other
/// value, or none, is a plain listener.
pub fn asks_for_probe(query: &WsQuery) -> bool {
    query.hil == Some(1)
}

fn status_text(s: &str, target: Option<String>) -> String {
    serde_json::to_string(&ServerMsg::AudioStatus {
        status: s.into(),
        target,
    })
    .unwrap_or_default()
}

fn status(s: &str, target: Option<String>) -> Message {
    Message::Text(status_text(s, target).into())
}

/// The listen slot of `mix` (0: the engineer's mix).
pub fn slot_of(state: &AppState, mix: &MixId) -> usize {
    let engineer = state
        .engine
        .mirror()
        .topology
        .as_ref()
        .map(|t| t.engineer.clone());
    usize::from(engineer.as_ref() != Some(mix))
}

/// Has the engine send the sound of `mix`; no harm when it already does.
async fn tap(state: &AppState, mix: &MixId) -> Result<(), EngineError> {
    let cmd = Cmd::StartListen { mix: mix.clone() };
    state.engine.request(cmd, None).await.map(drop)
}

/// Whether asking again by itself may help: the engine is away or not ready
/// yet. A place that another mix holds is given to whoever asks anew.
fn is_away(why: &EngineError) -> bool {
    !matches!(why, EngineError::Refused(b) if b.code == ErrCode::NoSource)
}

/// Registers one more listener of `mix`; the first one starts the tap.
async fn start(state: &AppState, mix: &MixId) -> Result<(), EngineError> {
    tap(state, mix).await?;
    *state
        .listeners
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(mix.clone())
        .or_default() += 1;
    Ok(())
}

/// [`start`] for a mix that was asked for while the engine was away.
async fn start_again(state: &AppState, mix: &MixId) -> Result<(), EngineError> {
    tokio::time::timeout(ASK_WITHIN, start(state, mix))
        .await
        .unwrap_or(Err(EngineError::Timeout))
}

/// Whether the slot of `mix` may carry it: not once another mix has it, as
/// when that one was quicker after the engine's restart.
fn is_ours(state: &AppState, mix: &MixId) -> bool {
    let slot = slot_of(state, mix);
    let mirror = state.engine.mirror();
    mirror.transient.listen[slot]
        .as_ref()
        .is_none_or(|held| held == mix)
}

/// Nobody waits for `mix` any more. A request that was not answered in time
/// may have started its tap all the same, with no listener to stop it.
async fn forget(state: &AppState, mix: &MixId) {
    let is_heard = state
        .listeners
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_key(mix);
    if !is_heard {
        let cmd = Cmd::StopListen { mix: mix.clone() };
        let done = state.engine.request(cmd, None).await;
        tracing::debug!(%mix, ?done, "a listen nobody waits for any more");
    }
}

/// One listener of `mix` left; the last one stops the tap.
async fn stop(state: &AppState, mix: &MixId) {
    let last = {
        let mut l = state
            .listeners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match l.get_mut(mix) {
            Some(n) if *n > 1 => {
                *n -= 1;
                false
            }
            Some(_) => {
                l.remove(mix);
                true
            }
            None => false,
        }
    };
    if last
        && let Err(e) = state
            .engine
            .request(Cmd::StopListen { mix: mix.clone() }, None)
            .await
    {
        tracing::warn!(%mix, error = %e, "stopping the listen tap failed");
    }
}

/// A session's subscriptions for the slot it listens to: the slot's own
/// frames and, for a `&hil=1` session only, the slot's listen probe behind
/// its gate.
pub struct Feeds {
    pub listen: broadcast::Receiver<Bytes>,
    pub probe: Option<broadcast::Receiver<Bytes>>,
    gate: ProbeGate,
}

/// The feeds of `slot` (`hil`: [`asks_for_probe`]); without `hil` there is
/// no probe receiver at all.
pub fn feeds(media: &MediaLink, slot: usize, hil: bool) -> Feeds {
    Feeds {
        listen: media.subscribe(slot),
        probe: hil.then(|| media.subscribe_probe(slot)),
        gate: ProbeGate::default(),
    }
}

/// What a session sends next.
#[derive(Debug)]
pub enum Out {
    /// A frame for the socket; `edge` (`probe` / `listening`) is the status
    /// sent before it at a burst's edge. A probe frame never counts in the
    /// listen diagnostics.
    Frame {
        data: Bytes,
        probe: bool,
        edge: Option<&'static str>,
    },
    /// Frames this many behind were lost (logged).
    Lagged(u64),
    /// The media link is gone.
    Closed,
}

impl Feeds {
    /// The next frame to send. Cancel-safe at its awaits (the session's
    /// `select!`): a frame taken is sent or dropped before the next await.
    pub async fn next(&mut self) -> Out {
        self.next_at(std::time::Instant::now).await
    }

    /// [`Self::next`] on the clock `now`, read once per frame taken. Probe
    /// frames first: they stand in for the slot's frames of the same moment.
    async fn next_at(&mut self, mut now: impl FnMut() -> std::time::Instant) -> Out {
        let Self {
            listen,
            probe,
            gate,
        } = self;
        loop {
            let probe_frame = async {
                match probe.as_mut() {
                    Some(rx) => newest(rx).await,
                    None => std::future::pending().await,
                }
            };
            let (from_probe, got) = tokio::select! {
                biased;
                got = probe_frame => (true, got),
                got = newest(listen) => (false, got),
            };
            let data = match got {
                Ok(data) => data,
                Err(broadcast::error::RecvError::Lagged(n)) => return Out::Lagged(n),
                Err(broadcast::error::RecvError::Closed) => return Out::Closed,
            };
            let edge = if from_probe {
                gate.probe(now()).then_some("probe")
            } else {
                match gate.listen(now()) {
                    Pass::Drop => continue,
                    Pass::Send => None,
                    Pass::SendLeaving => Some("listening"),
                }
            };
            return Out::Frame {
                data,
                probe: from_probe,
                edge,
            };
        }
    }
}

async fn session(
    mut socket: WebSocket,
    state: AppState,
    headers: HeaderMap,
    viewer: crate::view::Viewer,
    hil: bool,
) {
    tracing::info!(hil, "Audio WebSocket connected");
    let mut current: Option<(MixId, String)> = None;
    // Asked for, and the engine was away.
    let mut wanted: Option<(MixId, String)> = None;
    let mut feed: Option<Feeds> = None;
    let mut last_audio = Instant::now();
    let mut first_logged = false;
    let mut line = Line::new();
    // Whether the last frame went out (`Line::takes`), to log each change.
    let mut takes = true;
    let mut over = std::pin::pin!(login::over(&state, &headers, &viewer));
    loop {
        let listening = feed.is_some();
        tokio::select! {
            msg = socket.recv() => {
                let text = match msg {
                    Some(Ok(Message::Pong(number))) => {
                        line.pong(&number);
                        continue;
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(message)) => {
                        line.heard();
                        let Message::Text(text) = message else {
                            continue;
                        };
                        text
                    }
                };
                let answer = match serde_json::from_str::<ClientMsg>(&text) {
                    Ok(ClientMsg::ListenStart { member_id }) => {
                        if let Some((mix, _)) = current.take() {
                            stop(&state, &mix).await;
                        }
                        if let Some((mix, _)) = wanted.take() {
                            forget(&state, &mix).await;
                        }
                        feed = None;
                        line.silent(None);
                        match state.page(&member_id) {
                            None => status("no_source", None),
                            Some(page) => match start(&state, &page.mix).await {
                                Ok(()) => {
                                    tracing::info!(target = %member_id, mix = %page.mix, hil, "Audio listen started");
                                    feed = Some(feeds(&state.media, slot_of(&state, &page.mix), hil));
                                    current = Some((page.mix.clone(), member_id.clone()));
                                    last_audio = Instant::now();
                                    status("listening", Some(member_id))
                                }
                                Err(e) => {
                                    if is_away(&e) {
                                        tracing::warn!(error = %e, "listen start failed: asked again every second");
                                        wanted = Some((page.mix.clone(), member_id));
                                    }
                                    status("no_source", None)
                                }
                            },
                        }
                    }
                    Ok(ClientMsg::ListenStop) => {
                        tracing::info!("Audio listen stopped");
                        if let Some((mix, _)) = current.take() {
                            stop(&state, &mix).await;
                        }
                        if let Some((mix, _)) = wanted.take() {
                            forget(&state, &mix).await;
                        }
                        feed = None;
                        line.silent(None);
                        status("stopped", None)
                    }
                    _ => continue,
                };
                if !within(socket.send(answer)).await {
                    break;
                }
            },
            () = &mut over => {
                tracing::info!(hil, "the listener's login is over: closing");
                let _ = ws_alive::within(ws_alive::CLOSE_WITHIN, socket.send(login::signed_out())).await;
                break;
            }
            beat = line.beat() => {
                let mut asks = false;
                let message = match beat {
                    Beat::Gone => {
                        let target = current.as_ref().map(|(_, id)| id.clone());
                        tracing::warn!(target = ?target, hil, "Audio WebSocket client silent: closing");
                        let _ = ws_alive::within(ws_alive::CLOSE_WITHIN, socket.send(ws_alive::silent_close())).await;
                        break;
                    }
                    Beat::Ping(number) => {
                        asks = true;
                        if listening && last_audio.elapsed() >= NO_SOUND {
                            line.silent(Some(status_text("no_source", None)));
                        }
                        Message::Ping(number.into())
                    }
                    Beat::Say(why) => Message::Text(why.into()),
                };
                if !within(socket.send(message)).await {
                    break;
                }
                if !asks {
                    continue;
                }
                if let Some((mix, target)) = current.take_if(|(mix, _)| !is_ours(&state, mix)) {
                    tracing::info!(%target, "another mix took the listener's place");
                    stop(&state, &mix).await;
                    feed = None;
                    line.silent(None);
                    if !within(socket.send(status("no_source", None))).await {
                        break;
                    }
                } else if let Some((mix, target)) = &current {
                    // An engine that was away knows of no listener any more.
                    if last_audio.elapsed() >= NO_SOUND {
                        let again = tokio::time::timeout(ASK_WITHIN, tap(&state, mix)).await;
                        tracing::debug!(%target, ?again, "a listener without a sound: the engine asked again");
                    }
                } else if let Some((mix, target)) = wanted.take() {
                    match start_again(&state, &mix).await {
                        Ok(()) => {
                            tracing::info!(%target, %mix, hil, "Audio listen started: the engine is back");
                            feed = Some(feeds(&state.media, slot_of(&state, &mix), hil));
                            last_audio = Instant::now();
                            let answer = status("listening", Some(target.clone()));
                            current = Some((mix, target));
                            if !within(socket.send(answer)).await {
                                break;
                            }
                        }
                        Err(e) if is_away(&e) => wanted = Some((mix, target)),
                        // Another mix is heard by now.
                        Err(_) => {}
                    }
                }
            },
            out = async { match feed.as_mut() { Some(f) => f.next().await, None => std::future::pending().await } }, if listening => {
                match out {
                    Out::Frame { .. } if current.as_ref().is_some_and(|(mix, _)| !is_ours(&state, mix)) => {}
                    Out::Frame { data, probe, edge } => {
                        last_audio = Instant::now();
                        line.silent(None);
                        if let Some(edge) = edge {
                            let target = current.as_ref().map(|(_, id)| id.clone());
                            tracing::info!(edge, target = ?target, "listen probe");
                            if !within(socket.send(status(edge, target))).await {
                                break;
                            }
                        }
                        let took = std::mem::replace(&mut takes, line.takes());
                        if took != takes {
                            let target = current.as_ref().map(|(_, id)| id.clone());
                            tracing::info!(takes, target = ?target, hil, "a listener far behind gets no frames until it caught up");
                        }
                        if !takes {
                            continue;
                        }
                        if !within(socket.send(Message::Binary(data))).await {
                            break;
                        }
                        if !probe {
                            state.media.forwarded();
                        }
                        if !first_logged {
                            tracing::info!("first binary frame forwarded on /ws/audio");
                            first_logged = true;
                        }
                    }
                    Out::Lagged(n) => {
                        tracing::debug!(skipped = n, "listen frames skipped");
                    }
                    Out::Closed => break,
                }
            }
        }
    }
    if let Some((mix, _)) = current.take() {
        stop(&state, &mix).await;
    }
    if let Some((mix, _)) = wanted.take() {
        forget(&state, &mix).await;
    }
    tracing::info!("Audio WebSocket disconnected");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_engineer_mix_is_slot_zero_once_the_topology_is_known() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(crate::site_view::tests::test_config(), dir.path());
        // No topology yet: every mix is taken as another mix's.
        assert_eq!(slot_of(&state, &MixId::new("engineer")), 1);
        assert_eq!(slot_of(&state, &MixId::new("member1")), 1);
    }

    /// What the page and the soak client read, letter for letter.
    #[test]
    fn a_status_on_the_wire() {
        let read = |text: String| serde_json::from_str::<serde_json::Value>(&text).unwrap();
        assert_eq!(
            read(status_text("listening", Some("member1".into()))),
            serde_json::json!({"event": "AudioStatus", "data": {"status": "listening", "target": "member1"}})
        );
        assert_eq!(
            read(status_text("no_source", None))["data"]["status"],
            "no_source"
        );
    }

    #[test]
    fn the_query_reads_hil() {
        let query = |q: &str| {
            let uri: axum::http::Uri = format!("/ws/audio?{q}").parse().unwrap();
            Query::<WsQuery>::try_from_uri(&uri).unwrap().0
        };
        assert_eq!(query("hil=1").hil, Some(1));
        assert_eq!(query("").hil, None);
        assert_eq!(query("hil=0").hil, Some(0));
    }

    #[test]
    fn only_hil_1_asks_for_the_probe() {
        let query = |hil| WsQuery {
            token: None,
            proto: None,
            talk: None,
            hil,
        };
        assert!(asks_for_probe(&query(Some(1))));
        assert!(!asks_for_probe(&query(None)), "a plain listener");
        assert!(!asks_for_probe(&query(Some(0))));
        assert!(!asks_for_probe(&query(Some(2))));
    }

    /// A place that another mix holds is not taken behind anybody's back
    /// when it gets free.
    #[test]
    fn only_an_engine_that_is_away_is_asked_again() {
        let refused = |code| {
            EngineError::Refused(iem_engine_proto::ErrorBody {
                code,
                msg: String::new(),
            })
        };
        assert!(!is_away(&refused(ErrCode::NoSource)));
        assert!(is_away(&refused(ErrCode::UnknownId)));
        assert!(is_away(&EngineError::Disconnected));
        assert!(is_away(&EngineError::Timeout));
    }

    #[test]
    fn a_socket_without_hil_holds_no_probe_feed() {
        let link = crate::engine::media::MediaLink::detached();
        for slot in [0, 1] {
            assert!(feeds(&link, slot, false).probe.is_none(), "slot {slot}");
            assert!(feeds(&link, slot, true).probe.is_some(), "slot {slot}");
        }
    }

    /// A feed on channels the test holds: (the slot's frames, the probe's, the feed).
    fn feed(hil: bool) -> (broadcast::Sender<Bytes>, broadcast::Sender<Bytes>, Feeds) {
        let (listen_tx, listen) = broadcast::channel(64);
        let (probe_tx, probe) = broadcast::channel(64);
        let feed = Feeds {
            listen,
            probe: hil.then_some(probe),
            gate: ProbeGate::default(),
        };
        (listen_tx, probe_tx, feed)
    }

    /// What `f` sends next (bounded: a feed that never answers fails here).
    async fn next(f: &mut Feeds, now: impl FnMut() -> std::time::Instant) -> Out {
        tokio::time::timeout(Duration::from_secs(5), f.next_at(now))
            .await
            .expect("an answer within 5 s")
    }

    /// A frame as (its one byte, a probe frame, the edge before it).
    fn frame(out: Out) -> (u8, bool, Option<&'static str>) {
        match out {
            Out::Frame { data, probe, edge } => (data[0], probe, edge),
            other => panic!("not a frame: {other:?}"),
        }
    }

    fn byte(b: u8) -> Bytes {
        Bytes::from(vec![b])
    }

    #[tokio::test]
    async fn a_hil_feed_sends_the_probe_in_place_of_the_slots_frames_and_names_its_edges() {
        let (listen_tx, probe_tx, mut f) = feed(true);
        let t0 = std::time::Instant::now();
        // One reading of the clock per frame taken.
        let mut clock = [0, 10, 30, 129, 130, 131]
            .map(|ms| t0 + Duration::from_millis(ms))
            .into_iter();
        let mut now = move || clock.next().expect("a time per frame");
        listen_tx.send(byte(1)).unwrap();
        assert_eq!(
            frame(next(&mut f, &mut now).await),
            (1, false, None),
            "no probe yet"
        );
        // A burst: probe frames, with the slot's own frames queued beside them.
        for b in [10, 11] {
            probe_tx.send(byte(b)).unwrap();
        }
        for b in [2, 3, 4] {
            listen_tx.send(byte(b)).unwrap();
        }
        assert_eq!(
            frame(next(&mut f, &mut now).await),
            (10, true, Some("probe")),
            "the first probe frame opens the burst"
        );
        assert_eq!(frame(next(&mut f, &mut now).await), (11, true, None));
        // Frame 2, 99 ms after the last probe frame, is dropped; frame 3, at
        // PROBE_HOLD, leaves the burst.
        assert_eq!(
            frame(next(&mut f, &mut now).await),
            (3, false, Some("listening"))
        );
        assert_eq!(frame(next(&mut f, &mut now).await), (4, false, None));
    }

    #[tokio::test]
    async fn a_plain_feed_sends_the_slots_frames_and_reports_lag_and_the_end() {
        let (listen_tx, probe_tx, mut f) = feed(false);
        assert!(probe_tx.send(byte(10)).is_err(), "nobody holds the probe");
        let t0 = std::time::Instant::now();
        let mut now = || t0;
        for b in [1, 2] {
            listen_tx.send(byte(b)).unwrap();
        }
        assert_eq!(frame(next(&mut f, &mut now).await), (1, false, None));
        assert_eq!(frame(next(&mut f, &mut now).await), (2, false, None));
        // 66 frames into a channel of 64: two lost, then the newest five.
        for b in 0..66 {
            listen_tx.send(byte(b)).unwrap();
        }
        assert!(matches!(next(&mut f, &mut now).await, Out::Lagged(2)));
        assert_eq!(frame(next(&mut f, &mut now).await), (61, false, None));
        drop(listen_tx);
        for b in 62..66 {
            assert_eq!(frame(next(&mut f, &mut now).await), (b, false, None));
        }
        assert!(matches!(next(&mut f, &mut now).await, Out::Closed));
    }

    /// Listen taps against the real engine (NullRt).
    #[cfg(unix)]
    mod live {
        use super::*;
        use crate::engine::testkit::{EngineHarness, wait_until};
        use iem_engine_proto::InputId;

        /// A frame one of the two listeners got.
        struct Got {
            hil: bool,
            probe: bool,
            edge: Option<&'static str>,
            data: Bytes,
        }

        fn got(hil: bool, out: Out) -> Option<Got> {
            match out {
                Out::Frame { data, probe, edge } => Some(Got {
                    hil,
                    probe,
                    edge,
                    data,
                }),
                Out::Lagged(_) => None,
                Out::Closed => panic!("the media link closed"),
            }
        }

        /// The decoded frame's peak.
        fn peak(dec: &mut opus::Decoder, packet: &[u8]) -> f32 {
            let mut out = [0f32; 2 * iem_engine_proto::FRAME_48K];
            let n = dec.decode_float(packet, &mut out, false).unwrap();
            assert_eq!(n, iem_engine_proto::FRAME_48K);
            out.iter().fold(0f32, |m, x| m.max(x.abs()))
        }

        fn decoder() -> opus::Decoder {
            opus::Decoder::new(48_000, opus::Channels::Stereo).unwrap()
        }

        /// The owner's rule (#9 2026-09-28) for the listen probe: a socket
        /// without `&hil=1` (any socket a member could hear) never gets a
        /// probe frame; the engineer's `&hil=1` socket gets the burst's
        /// tone in place of the slot's own frames.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_listener_without_hil_gets_only_silence_while_a_probe_runs_and_a_hil_listener_gets_the_tone()
         {
            let h = EngineHarness::start_with(|c| c.flags.test_signal = true);
            let (_d, s) = h.state().await;
            let media = s.media.clone();
            wait_until("the media pipe", || media.connected()).await;
            let m1 = MixId::new("member1");
            start(&s, &m1).await.unwrap();
            let slot = slot_of(&s, &m1);
            assert_eq!(slot, 1);
            let mut plain = feeds(&s.media, slot, false);
            let mut hil = feeds(&s.media, slot, true);
            // The tap runs, so the stream and its start fade-in do.
            let first = tokio::time::timeout(Duration::from_secs(5), plain.next())
                .await
                .expect("a frame of member1's tap within 5 s");
            assert!(matches!(
                first,
                Out::Frame {
                    probe: false,
                    edge: None,
                    ..
                }
            ));
            h.supervise(Cmd::HilTestSignal {
                input: InputId::new("mic1"),
                hz: 1000.0,
                dbfs: -20.0,
                ttl_s: 1.0,
                card_tx: vec![61, 62],
                listen: true,
            })
            .expect("the engine runs the listen probe");
            // Both listeners' frames in the order they came, until the burst
            // (1 s) is over and the hil listener was told so; ≤ 10 s.
            let mut all: Vec<Got> = Vec::new();
            let ended = |all: &[Got]| {
                all.iter().rev().filter(|g| g.hil).find_map(|g| g.edge) == Some("listening")
            };
            let t0 = std::time::Instant::now();
            while t0.elapsed() < Duration::from_millis(1500) || !ended(&all) {
                assert!(
                    t0.elapsed() < Duration::from_secs(10),
                    "the hil listener heard a burst begin and end within 10 s"
                );
                tokio::select! {
                    out = plain.next() => all.extend(got(false, out)),
                    out = hil.next() => all.extend(got(true, out)),
                    () = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
            let begun = all
                .iter()
                .position(|g| g.hil && g.edge == Some("probe"))
                .expect("the hil listener was told `probe`");
            let over = all
                .iter()
                .rposition(|g| g.hil && g.edge == Some("listening"))
                .expect("and then `listening`");
            // The plain listener: the slot's own frames only, silent, and
            // they went on while the probe ran.
            let mut dec = decoder();
            let mut during = 0;
            for (k, g) in all.iter().enumerate().filter(|(_, g)| !g.hil) {
                assert!(
                    !g.probe && g.edge.is_none(),
                    "frame {k}: a probe frame or an edge"
                );
                let p = peak(&mut dec, &g.data);
                assert!(p < 1e-4, "frame {k} of the plain listener peaks at {p}");
                during += usize::from((begun..over).contains(&k));
            }
            assert!(during >= 10, "{during} plain frames while the probe ran");
            // The hil listener: probe frames exactly inside its bursts, the
            // tone at −20 dBFS; the slot's own frames outside them, silent.
            let (mut probe_dec, mut own_dec) = (decoder(), decoder());
            let (mut in_burst, mut probes, mut loudest) = (false, 0, 0f32);
            for g in all.iter().filter(|g| g.hil) {
                match g.edge {
                    Some("probe") => in_burst = true,
                    Some("listening") => in_burst = false,
                    Some(other) => panic!("an unknown edge {other}"),
                    None => {}
                }
                assert_eq!(g.probe, in_burst, "a probe frame exactly inside a burst");
                if g.probe {
                    probes += 1;
                    loudest = loudest.max(peak(&mut probe_dec, &g.data));
                } else {
                    let p = peak(&mut own_dec, &g.data);
                    assert!(p < 1e-4, "the slot's own frame peaks at {p}");
                }
            }
            assert!(probes >= 10, "{probes} probe frames");
            let dbfs = 20.0 * loudest.log10();
            assert!(
                (dbfs + 20.0).abs() <= 1.0,
                "the probe's tone at {dbfs} dBFS"
            );
        }

        fn listeners(state: &AppState, mix: &MixId) -> Option<usize> {
            state
                .listeners
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(mix)
                .copied()
        }

        /// The engine's listen slots as the mirror has them.
        fn heard(state: &AppState) -> [Option<MixId>; 2] {
            state.engine.mirror().transient.listen.clone()
        }

        /// What one listener was sent within `wait`: how many frames, and
        /// the texts. The client answers the pings while it reads.
        async fn sent(
            mut socket: login::tests::Socket,
            wait: Duration,
        ) -> (login::tests::Socket, usize, Vec<String>) {
            tokio::task::spawn_blocking(move || {
                let start = std::time::Instant::now();
                let (mut frames, mut texts) = (0, Vec::new());
                while start.elapsed() < wait {
                    match socket.read().unwrap() {
                        tungstenite::Message::Binary(_) => frames += 1,
                        tungstenite::Message::Text(text) => texts.push(text.to_string()),
                        tungstenite::Message::Close(why) => panic!("closed: {why:?}"),
                        _ => {}
                    }
                }
                (socket, frames, texts)
            })
            .await
            .unwrap()
        }

        /// So many frames are a sound that goes on: half a second of it. How
        /// many come in a second is the soak's to judge; the engine here has
        /// no clock of a card, and with coverage on a busy machine it made
        /// 49 in two seconds instead of 100.
        const GOES_ON: usize = 25;

        /// The page's 3 s of silence (`rules::SILENT_MS`) never pass while
        /// the server is there: an empty text a second, before a
        /// `ListenStart`, beside the frames, and why once they stopped.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_listener_is_told_every_second_that_the_server_is_there_and_outlives_the_engine()
        {
            let mut h = EngineHarness::start();
            let (_d, s) = h.state().await;
            let media = s.media.clone();
            wait_until("the media pipe", || media.connected()).await;
            let port = login::tests::served(&s).await;
            let cookie = login::tests::pass_cookie("engineer");
            let headers = [("cookie", cookie.as_str())];
            let socket = login::tests::open(port, "/ws/audio", &headers)
                .await
                .unwrap();
            let secs = Duration::from_secs;
            let (mut socket, frames, texts) = sent(socket, secs(2)).await;
            assert_eq!(frames, 0, "nothing was asked for");
            assert!((1..=3).contains(&texts.len()), "{texts:?}");
            assert!(texts.iter().all(String::is_empty), "{texts:?}");

            let start = r#"{"cmd":"ListenStart","member_id":"member1"}"#;
            socket.send(tungstenite::Message::text(start)).unwrap();
            let (socket, frames, texts) = sent(socket, secs(2)).await;
            assert!(frames >= GOES_ON, "{frames} frames in 2 s");
            let said: Vec<_> = texts.iter().filter(|t| !t.is_empty()).collect();
            assert_eq!(said, [&status_text("listening", Some("member1".into()))]);
            assert!(texts.len() >= 2, "{texts:?}");

            // The engine goes, and with it the frames.
            let stopped = tokio::task::spawn_blocking(move || {
                h.shutdown();
                h
            });
            let mut h = stopped.await.unwrap();
            let (socket, _, texts) = sent(socket, secs(9)).await;
            let why = status_text("no_source", None);
            let first = texts.iter().position(|t| *t == why).expect("no_source");
            assert!(first >= 3, "after {first} s: {texts:?}");
            assert!(texts[first..].iter().all(|t| *t == why), "{texts:?}");
            assert!(texts.len() - first >= 2, "every second: {texts:?}");

            // Somebody who begins while it is away is told so once.
            let mut late = login::tests::open(port, "/ws/audio", &headers)
                .await
                .unwrap();
            late.send(tungstenite::Message::text(start)).unwrap();
            let (late, frames, texts) = sent(late, secs(2)).await;
            assert_eq!(frames, 0);
            assert_eq!(texts.iter().filter(|t| !t.is_empty()).count(), 1);
            assert!(texts.contains(&why), "{texts:?}");

            // Once it is back both hear it, without a word of theirs.
            h.start_again();
            let engine = s.engine.clone();
            wait_until("the engine again", || engine.connected()).await;
            wait_until("the media pipe again", || media.connected()).await;
            let (one, two) = tokio::join!(sent(socket, secs(5)), sent(late, secs(5)));
            for (_socket, frames, texts) in [&one, &two] {
                assert!(*frames >= GOES_ON, "{frames} frames in 5 s: {texts:?}");
                assert!(!texts.last().unwrap().contains("no_source"), "{texts:?}");
            }
            let listening = status_text("listening", Some("member1".into()));
            assert!(two.2.contains(&listening), "{:?}", two.2);
            assert_eq!(listeners(&s, &MixId::new("member1")), Some(2));

            // Whoever goes gives the place back.
            drop((one, two));
            wait_until("the place is free", || heard(&s) == [None, None]).await;
            assert_eq!(listeners(&s, &MixId::new("member1")), None);
        }

        /// Two mixes want the one place of a new engine: one gets it, and
        /// the other is not given its sound.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn after_a_restart_nobody_hears_the_mix_of_another_one() {
            let mut h = EngineHarness::start();
            let (_d, s) = h.state().await;
            let media = s.media.clone();
            wait_until("the media pipe", || media.connected()).await;
            let port = login::tests::served(&s).await;
            let cookie = login::tests::pass_cookie("engineer");
            let headers = [("cookie", cookie.as_str())];
            let listen = async |member: &str| {
                let opened = login::tests::open(port, "/ws/audio", &headers).await;
                let mut socket = opened.unwrap();
                let start = format!(r#"{{"cmd":"ListenStart","member_id":"{member}"}}"#);
                socket.send(tungstenite::Message::text(start)).unwrap();
                socket
            };
            let secs = Duration::from_secs;
            let (one, frames, _) = sent(listen("member1").await, secs(1)).await;
            assert!(frames > 0);
            let mut h = tokio::task::spawn_blocking(move || {
                h.shutdown();
                h
            })
            .await
            .unwrap();
            // Its own last frames, from before.
            let (one, _, _) = sent(one, secs(1)).await;
            let (two, frames, before) = sent(listen("member2").await, secs(1)).await;
            assert_eq!(frames, 0);
            h.start_again();
            let engine = s.engine.clone();
            wait_until("the engine again", || engine.connected()).await;
            // The first one asks after 5 s without a sound, the other each second.
            let (one, mut two) = tokio::join!(sent(one, secs(6)), sent(two, secs(6)));
            // It was told so when it asked, and not again.
            two.2.extend(before);
            let held = heard(&s)[1].clone().expect("a mix in the place");
            let (first, second) = (MixId::new("member1"), MixId::new("member2"));
            assert!([&first, &second].contains(&&held), "{held}");
            for (mix, (_, frames, texts)) in [(&first, &one), (&second, &two)] {
                if *mix == held {
                    assert!(*frames >= GOES_ON, "{mix}: {frames} frames, {texts:?}");
                    assert_eq!(listeners(&s, mix), Some(1));
                } else {
                    assert_eq!(*frames, 0, "{mix}: {texts:?}");
                    assert!(texts.contains(&status_text("no_source", None)));
                    assert_eq!(listeners(&s, mix), None);
                }
            }
        }

        /// A request without an answer in time may have started the tap.
        #[tokio::test]
        async fn a_mix_nobody_waits_for_any_more_gives_its_place_back() {
            let h = EngineHarness::start();
            let (_d, s) = h.state().await;
            let m1 = MixId::new("member1");
            tap(&s, &m1).await.unwrap();
            wait_until("the tap", || heard(&s)[1] == Some(m1.clone())).await;
            assert!(is_ours(&s, &m1));
            assert!(!is_ours(&s, &MixId::new("member2")));
            assert!(is_ours(&s, &MixId::new("engineer")));
            forget(&s, &m1).await;
            wait_until("the place is free", || heard(&s)[1].is_none()).await;
            // Not one that somebody hears.
            start(&s, &m1).await.unwrap();
            forget(&s, &m1).await;
            // The mirror after a later change: a stop would have shown before it.
            let later = Cmd::SetMix {
                mix: m1.clone(),
                volume_db: Some(-1.0),
                muted: None,
            };
            s.engine.request_applied(later, None).await.unwrap();
            assert_eq!(heard(&s)[1], Some(m1));
        }

        #[tokio::test]
        async fn listeners_share_a_tap_and_the_last_one_stops_it() {
            let h = EngineHarness::start();
            let (_d, s) = h.state().await;
            let m1 = MixId::new("member1");
            assert_eq!(slot_of(&s, &MixId::new("engineer")), 0);
            assert_eq!(slot_of(&s, &m1), 1);

            start(&s, &m1).await.unwrap();
            start(&s, &m1).await.unwrap();
            assert_eq!(listeners(&s, &m1), Some(2));
            wait_until("the member tap", || heard(&s)[1] == Some(m1.clone())).await;

            stop(&s, &m1).await;
            assert_eq!(listeners(&s, &m1), Some(1));
            // A later request is in the mirror, so a stop sent before it would show.
            let later = Cmd::SetMix {
                mix: m1.clone(),
                volume_db: Some(-1.0),
                muted: None,
            };
            s.engine.request_applied(later, None).await.unwrap();
            assert_eq!(heard(&s)[1], Some(m1.clone()), "one listener is left");

            stop(&s, &m1).await;
            assert_eq!(listeners(&s, &m1), None);
            wait_until("the tap to stop", || heard(&s)[1].is_none()).await;
        }
    }
}
