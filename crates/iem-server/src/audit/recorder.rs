//! Coalescing (#153): a fader drag or a preset's ramp sends many commands
//! for one control; the log keeps one entry per (context, control) — the
//! first old value and the last new value — once the control has been quiet
//! for [`QUIET`], when its session ends, or at the server's stop. An entry
//! whose new value is its old one (a drag that came back where it started)
//! is not written.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::Entry;

/// How long a control is quiet before its entry is written.
pub const QUIET: Duration = Duration::from_millis(1500);

struct Pending {
    entry: Entry,
    last: Instant,
}

#[derive(Default)]
struct Inner {
    /// (context, control) → the entry being built.
    pending: HashMap<(u64, String), Pending>,
    /// Entries written as they are (logins, a switch, an import's fields),
    /// whatever their values.
    ready: Vec<Entry>,
}

#[derive(Default)]
pub struct Recorder {
    inner: Mutex<Inner>,
}

fn changed(e: &Entry) -> bool {
    e.old != e.new
}

impl Recorder {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes `entry` under `ctx`: a control already pending in the context
    /// keeps its first old value and time and takes the new value.
    pub fn note(&self, ctx: u64, entry: Entry, now: Instant) {
        let mut inner = self.inner();
        let key = (ctx, entry.control.clone());
        match inner.pending.get_mut(&key) {
            Some(p) => {
                p.entry.new = entry.new;
                p.entry.last_ms = entry.last_ms;
                p.last = now;
            }
            None => {
                inner.pending.insert(key, Pending { entry, last: now });
            }
        }
    }

    /// Queues `entry` to be written as it is, at the next flush.
    pub fn now(&self, entry: Entry) {
        self.inner().ready.push(entry);
    }

    /// The entries to write at `now`: the ready ones, and each pending one
    /// quiet for [`QUIET`].
    pub fn due(&self, now: Instant) -> Vec<Entry> {
        self.take(|_, p| now.saturating_duration_since(p.last) >= QUIET)
    }

    /// The entries of the context `ctx` (a session that ended), and the
    /// ready ones.
    pub fn end(&self, ctx: u64) -> Vec<Entry> {
        self.take(|c, _| c == ctx)
    }

    /// Everything noted (the server stops).
    pub fn all(&self) -> Vec<Entry> {
        self.take(|_, _| true)
    }

    fn take(&self, done: impl Fn(u64, &Pending) -> bool) -> Vec<Entry> {
        let mut inner = self.inner();
        let mut out = std::mem::take(&mut inner.ready);
        let keys: Vec<(u64, String)> = inner
            .pending
            .iter()
            .filter(|((ctx, _), p)| done(*ctx, p))
            .map(|(k, _)| k.clone())
            .collect();
        for k in keys {
            if let Some(p) = inner.pending.remove(&k)
                && changed(&p.entry)
            {
                out.push(p.entry);
            }
        }
        // Oldest first; one millisecond's entries in control order, so a
        // file's order never depends on the map's.
        out.sort_by(|a, b| (a.ts_ms, &a.control).cmp(&(b.ts_ms, &b.control)));
        out
    }
}
