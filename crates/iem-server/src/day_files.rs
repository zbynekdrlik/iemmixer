//! A folder of one JSON-lines file per day, `<dir>/YYYY-MM-DD.jsonl`: each
//! day's file capped, files older than the kept days deleted when a new day's
//! file starts, and a line a power cut left unfinished never swallowing the
//! next one. The UI usage log (#150) and the audit log (#153) keep theirs
//! this way. Blocking file IO: callers run it through `spawn_blocking`.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use jiff::{ToSpan, civil::Date};

pub struct DayFiles {
    pub dir: PathBuf,
    /// A day's file stops growing here.
    pub max_day_bytes: u64,
    keep_days: u32,
    /// Names the log in its log lines.
    name: &'static str,
}

impl DayFiles {
    pub fn new(dir: &Path, max_day_bytes: u64, keep_days: u32, name: &'static str) -> Self {
        Self {
            dir: dir.to_path_buf(),
            max_day_bytes,
            keep_days,
            name,
        }
    }

    /// The first of the kept days that end with `today`.
    pub fn oldest(&self, today: Date) -> Date {
        today.saturating_sub(i64::from(self.keep_days - 1).days())
    }

    pub fn file(&self, day: Date) -> PathBuf {
        self.dir.join(format!("{day}.jsonl"))
    }

    /// Appends `text` (whole lines) to `day`'s file; false when it would
    /// pass the cap. A new day's file first deletes the days no longer kept
    /// (counted from `today`).
    pub fn append(&self, day: Date, today: Date, text: &str) -> io::Result<bool> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.file(day);
        if !path.try_exists()?
            && let Err(e) = self.prune(today)
        {
            // An old file that stays is no reason to lose today's lines.
            tracing::error!(log = self.name, error = %e, "pruning failed");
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

    /// The stored days with their files, oldest first (no folder yet: none).
    pub fn days(&self) -> io::Result<Vec<(Date, PathBuf)>> {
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
        let oldest = self.oldest(today);
        for (day, path) in self.days()? {
            if day < oldest {
                std::fs::remove_file(&path)?;
                tracing::info!(log = self.name, %day, "pruned");
            }
        }
        Ok(())
    }
}
