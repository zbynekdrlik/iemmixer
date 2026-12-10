//! The UI's usage log (#150, rules in `iem_core::usage`): one file of JSON
//! lines per day of the box's calendar, `<config dir>/ui-usage/YYYY-MM-DD.jsonl`,
//! kept [`KEEP_DAYS`] days. `POST /api/ui-usage` takes a page's events: a
//! mixer page's with its token, those of the landing and login pages without
//! one. The server is on the internet, so ids are strict, a day's file is
//! capped, and posts without a token get only a small part of it: a stranger
//! cannot crowd out the band's. `GET` is the engineer's summary.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::post;
use axum::{Json, Router};
use iem_core::ApiError;
use iem_core::usage::{
    MAX_AGE_MS, MAX_BATCH, PATH, UsageEvent, UsageKind, UsagePage, UsageRow, is_control_id,
};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan, civil::Date};
use serde::{Deserialize, Serialize};

use crate::AppState;

/// Over a year, so a control used once a year still shows.
pub const KEEP_DAYS: u32 = 400;

/// A day's file stops growing here: about 10 000 uses, far more than a
/// band makes.
const MAX_DAY_BYTES: u64 = 1_048_576;

/// The part of it posts without a token can fill (since the server started).
const MAX_PUBLIC_BYTES: u64 = 131_072;

/// A full batch of the longest ids fits.
const MAX_BODY: usize = 16_384;

/// One stored use.
#[derive(Debug, Serialize, Deserialize)]
struct Line {
    ts_ms: i64,
    page: UsagePage,
    control: String,
    kind: UsageKind,
}

/// Who sent a post.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sender {
    /// A page with a valid token.
    Band,
    /// No token: the landing and login pages, or a stranger.
    Public,
}

/// What was written on the day of the last post.
#[derive(Default)]
struct Written {
    day: Date,
    public_bytes: u64,
    /// No room left is logged once a day for each sender, not per post.
    warned: Vec<Sender>,
}

pub struct UsageStore {
    dir: PathBuf,
    /// One writer at a time: the caps are checked before the append.
    written: Mutex<Written>,
    max_day_bytes: u64,
    max_public_bytes: u64,
}

impl UsageStore {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            dir: config_dir.join("ui-usage"),
            written: Mutex::default(),
            max_day_bytes: MAX_DAY_BYTES,
            max_public_bytes: MAX_PUBLIC_BYTES,
        }
    }

    fn written(&self) -> MutexGuard<'_, Written> {
        self.written.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn file(&self, day: Date) -> PathBuf {
        self.dir.join(format!("{day}.jsonl"))
    }

    /// Stores `events`, which arrived at `now`; returns how many were stored
    /// (a full day takes no more). A new day's file prunes the old ones.
    pub fn append(
        &self,
        events: &[UsageEvent],
        sender: Sender,
        now: Timestamp,
        tz: &TimeZone,
    ) -> io::Result<usize> {
        let mut days: BTreeMap<Date, (String, usize)> = BTreeMap::new();
        for e in events {
            let age = i64::try_from(e.age_ms.min(MAX_AGE_MS)).unwrap_or(0);
            let ts_ms = now.as_millisecond() - age;
            let at = Timestamp::from_millisecond(ts_ms).map_err(io::Error::other)?;
            let line = serde_json::to_string(&Line {
                ts_ms,
                page: e.page,
                control: e.control.clone(),
                kind: e.kind,
            })
            .map_err(io::Error::other)?;
            let (text, n) = days.entry(at.to_zoned(tz.clone()).date()).or_default();
            text.push_str(&line);
            text.push('\n');
            *n += 1;
        }
        let today = now.to_zoned(tz.clone()).date();
        let mut written = self.written();
        if written.day != today {
            *written = Written {
                day: today,
                ..Written::default()
            };
        }
        let mut stored = 0;
        for (day, (text, n)) in days {
            let size = text.len() as u64;
            let room =
                sender == Sender::Band || written.public_bytes + size <= self.max_public_bytes;
            if !room || !self.write(day, today, &text)? {
                if !written.warned.contains(&sender) {
                    written.warned.push(sender);
                    tracing::warn!(%day, ?sender, "ui usage: no room left today, events are dropped");
                }
                continue;
            }
            if sender == Sender::Public {
                written.public_bytes += size;
            }
            stored += n;
        }
        Ok(stored)
    }

    /// Appends `text` to `day`'s file; false when the file is full.
    fn write(&self, day: Date, today: Date, text: &str) -> io::Result<bool> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.file(day);
        if !path.try_exists()?
            && let Err(e) = self.prune(today)
        {
            // An old file that stays is no reason to lose today's.
            tracing::error!(error = %e, "ui usage: pruning failed");
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)?;
        let size = file.metadata()?.len();
        if size + text.len() as u64 > self.max_day_bytes {
            return Ok(false);
        }
        // A line a power cut left unfinished must not swallow the next one.
        let mut last = *b"\n";
        if size > 0 {
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
        }
        if last != *b"\n" {
            file.write_all(b"\n")?;
        }
        file.write_all(text.as_bytes())?;
        Ok(true)
    }

    /// The stored days with their files, oldest first.
    fn days(&self) -> io::Result<Vec<(Date, PathBuf)>> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut days = Vec::new();
        for entry in entries {
            let path = entry?.path();
            let day = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".jsonl"))
                .and_then(|n| n.parse::<Date>().ok());
            if let Some(day) = day {
                days.push((day, path));
            }
        }
        days.sort();
        Ok(days)
    }

    fn prune(&self, today: Date) -> io::Result<()> {
        let oldest = first_day(today, KEEP_DAYS);
        for (day, path) in self.days()? {
            if day < oldest {
                std::fs::remove_file(&path)?;
                tracing::info!(%day, "ui usage: pruned");
            }
        }
        Ok(())
    }

    /// Each control's use over the last `days` days, today included, most
    /// used first. A line cut short by a power cut is skipped.
    pub fn summary(&self, today: Date, days: u32) -> io::Result<Vec<UsageRow>> {
        let oldest = first_day(today, days);
        let mut rows: BTreeMap<(UsagePage, String, UsageKind), (UsageRow, Date)> = BTreeMap::new();
        for (day, path) in self.days()? {
            if day < oldest {
                continue;
            }
            for line in io::BufReader::new(std::fs::File::open(&path)?).split(b'\n') {
                let Ok(l) = serde_json::from_slice::<Line>(&line?) else {
                    continue;
                };
                let (row, last_day) = rows
                    .entry((l.page, l.control.clone(), l.kind))
                    .or_insert_with(|| {
                        let row = UsageRow {
                            page: l.page,
                            control: l.control,
                            kind: l.kind,
                            count: 0,
                            days: 1,
                            first_ms: l.ts_ms,
                            last_ms: l.ts_ms,
                        };
                        (row, day)
                    });
                row.count += 1;
                row.first_ms = row.first_ms.min(l.ts_ms);
                row.last_ms = row.last_ms.max(l.ts_ms);
                if *last_day != day {
                    row.days += 1;
                    *last_day = day;
                }
            }
        }
        let mut rows: Vec<UsageRow> = rows.into_values().map(|(row, _)| row).collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.count));
        Ok(rows)
    }
}

/// The first of the `days` days that end with `today`.
fn first_day(today: Date, days: u32) -> Date {
    today.saturating_sub(i64::from(days.clamp(1, KEEP_DAYS) - 1).days())
}

type Reject = (StatusCode, Json<ApiError>);

fn failed(what: &'static str, e: &dyn std::fmt::Display) -> Reject {
    tracing::error!(error = %e, "ui usage: {what} failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ApiError::new("USAGE_ERROR", what)),
    )
}

/// Who sent the request: nobody's token is a refusal, no token is the public.
async fn sender(state: &AppState, headers: &HeaderMap) -> Result<Sender, Reject> {
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        return Ok(Sender::Public);
    };
    let token = value.to_str().ok().and_then(|h| h.strip_prefix("Bearer "));
    let claims = {
        let config = state.config.read().await;
        crate::mixer_ws::claims_of(token, &config.jwt_secret)?
    };
    if !crate::auth::subject_known(state, &claims) {
        return Err(crate::auth::subject_gone());
    }
    Ok(Sender::Band)
}

/// `POST /api/ui-usage`: a page's events.
async fn post_usage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(events): Json<Vec<UsageEvent>>,
) -> Result<StatusCode, Reject> {
    let sender = sender(&state, &headers).await?;
    if sender == Sender::Public && !events.iter().all(|e| e.page.is_public()) {
        return Err((StatusCode::UNAUTHORIZED, Json(ApiError::unauthorized())));
    }
    if events.len() > MAX_BATCH || !events.iter().all(|e| is_control_id(&e.control)) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ApiError::new("BAD_USAGE", "Not a page's usage events")),
        ));
    }
    let store = state.usage_store.clone();
    tokio::task::spawn_blocking(move || {
        store.append(&events, sender, Timestamp::now(), &TimeZone::system())
    })
    .await
    .map_err(|e| failed("store", &e))?
    .map_err(|e| failed("store", &e))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Window {
    days: Option<u32>,
}

/// `GET /api/ui-usage?days=N` (engineer; all kept days without `days`).
async fn get_usage(
    State(state): State<AppState>,
    Query(window): Query<Window>,
    headers: HeaderMap,
) -> Result<Json<Vec<UsageRow>>, Reject> {
    crate::routes::require_engineer(&state, &headers).await?;
    let store = state.usage_store.clone();
    let days = window.days.unwrap_or(KEEP_DAYS);
    tokio::task::spawn_blocking(move || store.summary(jiff::Zoned::now().date(), days))
        .await
        .map_err(|e| failed("summary", &e))?
        .map_err(|e| failed("summary", &e))
        .map(Json)
}

/// Routes owned by this module.
pub fn usage_routes() -> Router<AppState> {
    Router::new().route(
        PATH,
        post(post_usage)
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .get(get_usage),
    )
}

#[cfg(test)]
mod tests;
