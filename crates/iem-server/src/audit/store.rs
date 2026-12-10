//! The audit log's files (#153): one file of JSON lines per UTC day,
//! `<config dir>/audit/YYYY-MM-DD.jsonl`, kept [`KEEP_DAYS`] days, each
//! capped at [`MAX_DAY_BYTES`]. Written only through `spawn_blocking`, never
//! on the engine's realtime path (the engine is another process).

use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};

use super::Entry;

/// About three months: long enough to answer "who changed it" for a mix
/// that was set weeks before anyone noticed.
pub const KEEP_DAYS: u32 = 90;

/// A day's file stops growing here: about 10 000 entries, far more than a
/// rehearsal makes; 90 full days are about 360 MiB.
pub const MAX_DAY_BYTES: u64 = 4 * 1_048_576;

/// The most entries one read answers.
pub const MAX_LIMIT: usize = 5_000;

/// What a read asks for.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
pub struct Query {
    /// The person whose mix it was (or whose page sent it).
    pub person: Option<String>,
    /// A part of the control's name.
    pub control: Option<String>,
    /// Unix milliseconds, inclusive.
    pub from: Option<i64>,
    /// Unix milliseconds, inclusive.
    pub to: Option<i64>,
    pub limit: Option<usize>,
}

impl Query {
    fn takes(&self, e: &Entry) -> bool {
        let person = self
            .person
            .as_deref()
            .is_none_or(|p| e.person.as_deref() == Some(p) || e.page.as_deref() == Some(p));
        let control = self
            .control
            .as_deref()
            .is_none_or(|c| e.control.contains(c));
        let from = self.from.is_none_or(|f| e.ts_ms >= f);
        let to = self.to.is_none_or(|t| e.ts_ms <= t);
        person && control && from && to
    }

    fn limit(&self) -> usize {
        self.limit.unwrap_or(500).clamp(1, MAX_LIMIT)
    }
}

/// The UTC day of a Unix millisecond.
pub fn day_of(ts_ms: i64) -> Date {
    Timestamp::from_millisecond(ts_ms)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned(TimeZone::UTC)
        .date()
}

#[derive(Default)]
struct Written {
    /// The day a full file was last warned of: once a day, not per entry.
    warned: Option<Date>,
}

pub struct AuditStore {
    dir: PathBuf,
    written: Mutex<Written>,
    max_day_bytes: u64,
}

impl AuditStore {
    pub fn new(config_dir: &Path) -> Self {
        Self::with_cap(config_dir, MAX_DAY_BYTES)
    }

    pub fn with_cap(config_dir: &Path, max_day_bytes: u64) -> Self {
        Self {
            dir: config_dir.join("audit"),
            written: Mutex::default(),
            max_day_bytes,
        }
    }

    fn written(&self) -> MutexGuard<'_, Written> {
        self.written.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn file(&self, day: Date) -> PathBuf {
        self.dir.join(format!("{day}.jsonl"))
    }

    /// Appends `entries` to the files of their days (`today` prunes old
    /// files when a new one starts); returns how many were stored. An entry
    /// that does not fit its day's file is dropped (one warn line a day).
    pub fn append(&self, entries: &[Entry], today: Date) -> io::Result<usize> {
        let mut stored = 0;
        for e in entries {
            let mut line = serde_json::to_string(e).map_err(io::Error::other)?;
            line.push('\n');
            let day = day_of(e.ts_ms);
            if self.write(day, today, &line)? {
                stored += 1;
            } else if self.first_full(day) {
                tracing::warn!(%day, cap = self.max_day_bytes, "audit: the day's file is full, entries are dropped");
            }
        }
        Ok(stored)
    }

    /// Whether `day`'s file being full is news: warned once a day, not per
    /// entry.
    pub(super) fn first_full(&self, day: Date) -> bool {
        let mut w = self.written();
        if w.warned == Some(day) {
            return false;
        }
        w.warned = Some(day);
        true
    }

    /// Appends `text` to `day`'s file; false when it would pass the cap.
    fn write(&self, day: Date, today: Date, text: &str) -> io::Result<bool> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.file(day);
        if !path.try_exists()?
            && let Err(e) = self.prune(today)
        {
            // An old file that stays is no reason to lose today's entries.
            tracing::error!(error = %e, "audit: pruning failed");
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
        let oldest = today.saturating_sub(i64::from(KEEP_DAYS - 1).days());
        for (day, path) in self.days()? {
            if day < oldest {
                std::fs::remove_file(&path)?;
                tracing::info!(%day, "audit: pruned");
            }
        }
        Ok(())
    }

    /// The entries `q` takes, newest first, at most its limit. Days are read
    /// newest first and the read stops once a day filled the limit (every
    /// entry of a day is newer than any of the day before). A line cut short
    /// by a power cut is skipped.
    pub fn query(&self, q: &Query) -> io::Result<Vec<Entry>> {
        let limit = q.limit();
        let first = q.from.map(day_of);
        let last = q.to.map(day_of);
        let mut out = Vec::new();
        for (day, path) in self.days()?.into_iter().rev() {
            if first.is_some_and(|f| day < f) || last.is_some_and(|l| day > l) {
                continue;
            }
            let mut found: Vec<Entry> = Vec::new();
            for line in io::BufReader::new(std::fs::File::open(&path)?).split(b'\n') {
                let Ok(e) = serde_json::from_slice::<Entry>(&line?) else {
                    continue;
                };
                if q.takes(&e) {
                    found.push(e);
                }
            }
            found.sort_by_key(|e| std::cmp::Reverse(e.ts_ms));
            out.extend(found);
            if out.len() >= limit {
                break;
            }
        }
        out.truncate(limit);
        Ok(out)
    }
}
