//! Web Push to the engineer's devices: the mixer app (the PWA) on the
//! engineer page subscribes them (`push_subscriptions.json`).
//! They are the one audience, the one the predecessor's alerts reached
//! (owner decision, #9 2026-09-28: "I added the PWA, allowed notifications
//! and everything worked"): SOS (F20) and the technical alarms — the
//! alarm unit's through `iem-server notify --to alarm`, the running server's
//! refused scheduled backup through [`push_alarm`]. (The band-activity
//! notice was removed by the owner's decision of 2026-10-06, #38: no input
//! level stands for the band playing.)
//!
//! Notify mode sends once and exits; `iem-server notify --count alarm`
//! prints how many subscriptions an alarm would go to (the box's HIL gate
//! needs at least one). Both only read.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use wstack_push::{Device, Key, Note, Push, Sent};

use crate::AppState;
use crate::push_store::PushStore;

/// So many devices are written to at the same time.
const AT_ONCE: usize = 16;
/// A service that cannot now and names no time is asked again after this.
const SOON: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 3 });
/// One that wants longer than this is not waited for: the notice is old then.
const LONGEST: Duration = Duration::from_secs(30);
/// The same for a notice from the command line: the alarm unit stops it after
/// 30 s, and each of its two requests may take 10.
const LONGEST_CLI: Duration = Duration::from_secs(5);

/// What a notice from the command line is. It goes to the engineer's
/// devices, the one audience.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// A technical alarm (the alarm unit's).
    Alarm,
}

impl Audience {
    /// `alarm`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "alarm" => Some(Self::Alarm),
            _ => None,
        }
    }
}

/// A member calls for the engineer (SOS). The page shows it under the same
/// tag (`sw.js`), so a phone has it once.
pub fn sos_note(name: &str) -> Note {
    Note {
        tag: Some("iem-alert".into()),
        stays: true,
        shakes: vec![500, 200, 500, 200, 500],
        urgent: true,
        ..Note::new(format!("IEM Alert: {name}"), format!("{name} needs help!"))
    }
}

/// An alarm or notice. Its tag comes from the text: the same notice again
/// replaces itself on the phone, a different one shows on its own (the alarm
/// unit's and the server's alarms reach the same devices).
pub fn alarm_note(title: &str, body: &str) -> Note {
    let mut hasher = Sha256::new();
    hasher.update(title.len().to_le_bytes());
    hasher.update(title.as_bytes());
    hasher.update(body.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    Note {
        tag: Some(format!("iem-alarm-{hex}")),
        stays: true,
        shakes: vec![300, 100, 300],
        urgent: true,
        ..Note::new(title, body)
    }
}

/// The band was switched (#58 design §7): the lineup that plays now, by name
/// only (who switched stays in the server's log). It asks for nothing, so it
/// does not stay, and the next switch replaces it.
pub fn lineup_note(name: &str) -> Note {
    Note {
        tag: Some("iem-lineup".into()),
        ..Note::new("Zmena kapely", format!("Teraz hrá {name}."))
    }
}

/// What sends the notices. Without a contact that the services take there are
/// none, and the mixer runs.
pub fn sender(key: Option<Key>, contact: &str) -> Option<Arc<Push>> {
    Push::new(key?, contact)
        .inspect_err(|e| tracing::error!("no notices to the phones (vapid_subject): {e}"))
        .ok()
        .map(Arc::new)
}

/// What came of a notice.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Told {
    /// How many devices took it.
    pub sent: usize,
    /// The addresses of those that are no more.
    pub gone: Vec<String>,
}

/// How long to wait before a busy service is asked again, if at all.
fn wait(named: Option<Duration>, longest: Duration) -> Option<Duration> {
    Some(named.unwrap_or(SOON)).filter(|after| *after <= longest)
}

/// Sends `note` to every device at the same time, so that one that is slow or
/// no more does not keep the others waiting (#207). The newest is the phone in
/// use, so it comes first. A busy service is asked once more, when it does not
/// want more than `longest`.
pub async fn send_to(push: &Arc<Push>, devices: &[Device], note: &Note, longest: Duration) -> Told {
    let places = Arc::new(Semaphore::new(AT_ONCE));
    let mut all = JoinSet::new();
    for device in devices.iter().rev() {
        let (push, places) = (Arc::clone(push), Arc::clone(&places));
        let (device, note) = (device.clone(), note.clone());
        all.spawn(async move {
            let first = {
                // Never closed.
                let _place = places.acquire().await;
                push.send(&device, &note).await
            };
            let Sent::Later(after) = first else {
                return (device, first);
            };
            let Some(after) = wait(after, longest) else {
                return (device, first);
            };
            tokio::time::sleep(after).await;
            let _place = places.acquire().await;
            let second = push.send(&device, &note).await;
            (device, second)
        });
    }
    let mut told = Told::default();
    while let Some(done) = all.join_next().await {
        match done {
            Ok((_, Sent::Sent)) => told.sent += 1,
            Ok((device, Sent::Gone)) => told.gone.push(device.endpoint),
            // The part has logged why.
            Ok((_, Sent::Later(_) | Sent::Refused(_))) => {}
            Err(e) => tracing::error!("a notice was not sent: {e}"),
        }
    }
    told
}

/// To the engineer's devices from the running server: SOS (F20, F21) and
/// [`push_alarm`]. Those that are no more are dropped from the store. Returns
/// how many devices took it.
pub async fn push_engineers(state: &AppState, note: &Note) -> usize {
    let Some(push) = &state.push else {
        return 0;
    };
    let devices = state.push_store.read().await.all().to_vec();
    let told = send_to(push, &devices, note, LONGEST).await;
    if !told.gone.is_empty() {
        tracing::info!(
            gone = told.gone.len(),
            "devices that are no more are dropped"
        );
        state.push_store.write().await.remove(&told.gone);
    }
    told.sent
}

/// A technical alarm from the running server (a scheduled backup it
/// refused, `backup_daemon`) to the engineer's devices: how many took it.
pub async fn push_alarm(state: &AppState, title: &str, body: &str) -> usize {
    push_engineers(state, &alarm_note(title, body)).await
}

/// `iem-server notify --to <audience> <title> <body>`: one notice to the
/// engineer's devices of the site at `config_path`, without a running
/// server. Returns how many devices took it. It only reads: an expired
/// subscription stays (the running server drops it).
pub async fn run_cli(
    config_path: &Path,
    to: Audience,
    title: &str,
    body: &str,
) -> anyhow::Result<usize> {
    run_by(config_path, to, title, body, |push| push).await
}

/// [`run_cli`] with the sender as `with` makes it: the tests are a service
/// of their own.
async fn run_by(
    config_path: &Path,
    to: Audience,
    title: &str,
    body: &str,
    with: impl FnOnce(Push) -> Push,
) -> anyhow::Result<usize> {
    let config = iem_core::Config::load(config_path)?;
    let dir = crate::provision::config_dir_of(config_path);
    let devices = match to {
        Audience::Alarm => PushStore::read(&dir)?,
    };
    if devices.is_empty() {
        return Ok(0);
    }
    // Read only: a notice never creates the runtime secrets (see
    // `secrets::load_vapid`).
    let key = crate::secrets::load_vapid(&dir.join(crate::secrets::SECRETS_DIR))?;
    let push = Arc::new(with(Push::new(key, &config.vapid_subject)?));
    Ok(
        send_to(&push, &devices, &alarm_note(title, body), LONGEST_CLI)
            .await
            .sent,
    )
}

/// `iem-server notify --count alarm`: how many subscriptions an alarm to
/// the site at `config_path` would go to. It only reads.
pub fn count_cli(config_path: &Path) -> anyhow::Result<usize> {
    iem_core::Config::load(config_path)?;
    let dir = crate::provision::config_dir_of(config_path);
    Ok(PushStore::read(&dir)?.len())
}

#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;
