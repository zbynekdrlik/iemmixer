//! The UI's usage log (#150, rules in `iem_core::usage`): one file of JSON
//! lines per day of the box's calendar, `<config dir>/ui-usage/YYYY-MM-DD.jsonl`,
//! kept [`KEEP_DAYS`] days. `POST /api/ui-usage` takes a page's events
//! without a token (the landing and login pages have none), so ids are
//! strict and a day's file is capped; `GET` is the engineer's summary.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode};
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
/// band makes, and what a stranger's posts can fill.
const MAX_DAY_BYTES: u64 = 1_048_576;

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

pub struct UsageStore {
    dir: PathBuf,
    /// One writer at a time: the cap is checked before the append.
    write: Mutex<()>,
    max_day_bytes: u64,
}

impl UsageStore {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            dir: config_dir.join("ui-usage"),
            write: Mutex::new(()),
            max_day_bytes: MAX_DAY_BYTES,
        }
    }

    fn file(&self, day: Date) -> PathBuf {
        self.dir.join(format!("{day}.jsonl"))
    }

    /// Stores `events`, which arrived at `now`; returns how many were stored
    /// (a full day takes no more). A new day's file prunes the old ones.
    pub fn append(
        &self,
        events: &[UsageEvent],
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
        let _one = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        std::fs::create_dir_all(&self.dir)?;
        let mut stored = 0;
        for (day, (text, n)) in days {
            let path = self.file(day);
            let size = match std::fs::metadata(&path) {
                Ok(m) => m.len(),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    self.prune(now.to_zoned(tz.clone()).date())?;
                    0
                }
                Err(e) => return Err(e),
            };
            if size + text.len() as u64 > self.max_day_bytes {
                tracing::warn!(%day, dropped = n, "ui usage: the day's file is full");
                continue;
            }
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?
                .write_all(text.as_bytes())?;
            stored += n;
        }
        Ok(stored)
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

/// `POST /api/ui-usage`: a page's events.
async fn post_usage(
    State(state): State<AppState>,
    Json(events): Json<Vec<UsageEvent>>,
) -> Result<StatusCode, Reject> {
    if events.len() > MAX_BATCH || !events.iter().all(|e| is_control_id(&e.control)) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ApiError::new("BAD_USAGE", "Not a page's usage events")),
        ));
    }
    let store = state.usage_store.clone();
    tokio::task::spawn_blocking(move || {
        store.append(&events, Timestamp::now(), &TimeZone::system())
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
