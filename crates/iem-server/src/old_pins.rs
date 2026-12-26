//! The way back to a server before #189, for one release: it reads its PINs
//! from `pin_hashes.json` and ends login tokens by `token_floor.json`. With
//! the next release this file goes, and with it `pin_hashes.json`,
//! `token_floor.json` and [`CARRIED_FILE`].
//!
//! [`carry`] brings `pins.json` and the old files together at every start;
//! after a change of a PIN [`hand_back`] brings it to the old files. Both hold the same argon2id hashes (one
//! pepper), so a hash is copied as it is and every PIN stays valid. Which
//! side changed is told by [`CARRIED_FILE`], the old file's hashes as this
//! server last left them:
//!
//! - The old file differs from it: an older server ran in between
//!   (`deploy.sh --back`) and somebody changed or lost a PIN there. That
//!   change goes to `pins.json`. The first start after the update is the
//!   same case: everything is news.
//! - `pins.json` differs from the old file: a PIN was changed here. The
//!   floor of that person's tokens is raised first, then the old file takes
//!   the hash, so an older server takes neither the old PIN nor a token that
//!   was issued with it.
//!
//! Every step leaves files from which the next run goes on, so one power cut
//! in between loses nothing. (Two faults can: with [`CARRIED_FILE`] never
//! written and a later change missing in the old file, the old file counts.)

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::pin_store::{ENGINEER_ID, PINS_FILE};
use crate::secrets::replace_private;

/// The older servers' PIN hashes.
pub const PIN_HASHES_FILE: &str = "pin_hashes.json";
/// Subject → the Unix second before which an older server takes no token.
pub const TOKEN_FLOOR_FILE: &str = "token_floor.json";
/// The hashes of [`PIN_HASHES_FILE`] as this server last left them.
pub const CARRIED_FILE: &str = "pin_hashes_carried.json";

/// Name → argon2id hash.
type Hashes = BTreeMap<String, String>;

/// [`PIN_HASHES_FILE`] as the older servers read it.
#[derive(Debug, Default, Serialize, Deserialize)]
struct OldFile {
    #[serde(default)]
    engineer: Option<String>,
    #[serde(default)]
    members: Hashes,
    /// Hashes a much older server kept of people it archived (#58): no
    /// login, and never written back.
    #[serde(default, skip_serializing)]
    archived: Hashes,
}

impl OldFile {
    fn of(hashes: &Hashes) -> Self {
        let mut members = hashes.clone();
        Self {
            engineer: members.remove(ENGINEER_ID),
            members,
            archived: Hashes::new(),
        }
    }

    fn hashes(&self) -> Hashes {
        let engineer = self.engineer.clone().map(|h| (ENGINEER_ID.to_string(), h));
        self.members.clone().into_iter().chain(engineer).collect()
    }
}

/// What `file` of `dir` holds; `None` when it is not there. Anything else in
/// it is an error that names the file and never shows its text.
fn read<T: DeserializeOwned>(dir: &Path, file: &str) -> io::Result<Option<T>> {
    let path = dir.join(file);
    match std::fs::read(&path) {
        Ok(text) => serde_json::from_slice(&text).map(Some).map_err(|e| {
            // Where it is wrong, not what is there: that may be a PIN.
            wrong(&path, &format!("no JSON of its kind at line {}", e.line()))
        }),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn wrong(path: &Path, why: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, format!("{}: {why}", path.display()))
}

fn write<T: Serialize>(dir: &Path, file: &str, what: &T) -> io::Result<()> {
    let text = serde_json::to_vec_pretty(what).map_err(io::Error::other)?;
    replace_private(&dir.join(file), &text)
}

/// Never plaintext: a file that holds anything but argon2id hashes is an
/// error, never read as nobody.
fn check<'a>(dir: &Path, file: &str, of: impl IntoIterator<Item = &'a Hashes>) -> io::Result<()> {
    for (name, hash) in of.into_iter().flatten() {
        if !hash.starts_with("$argon2id$") {
            return Err(wrong(
                &dir.join(file),
                &format!("the PIN entry for {name} is not an argon2id hash"),
            ));
        }
    }
    Ok(())
}

fn read_old(dir: &Path) -> io::Result<Option<OldFile>> {
    let old: Option<OldFile> = read(dir, PIN_HASHES_FILE)?;
    if let Some(old) = &old {
        check(dir, PIN_HASHES_FILE, [&old.hashes(), &old.archived])?;
    }
    Ok(old)
}

fn read_pins(dir: &Path) -> io::Result<Option<Hashes>> {
    let pins: Option<Hashes> = read(dir, PINS_FILE)?;
    check(dir, PINS_FILE, &pins)?;
    Ok(pins)
}

/// Whether any PIN is stored in `dir`, by this server or an older one: a new
/// pepper would void each of them.
pub fn any_pin(dir: &Path) -> io::Result<bool> {
    let old = read_old(dir)?.is_some_and(|old| !old.hashes().is_empty());
    let new = read_pins(dir)?.is_some_and(|pins| !pins.is_empty());
    Ok(old || new)
}

/// The names whose hash differs in the two.
fn changed(a: &Hashes, b: &Hashes) -> BTreeSet<String> {
    let names = a.keys().chain(b.keys());
    names.filter(|n| a.get(*n) != b.get(*n)).cloned().collect()
}

/// `pins.json` once what an older server changed since `carried` is in it.
fn with_the_old_news(pins: Option<Hashes>, old: &Hashes, carried: Option<&Hashes>) -> Hashes {
    let (Some(mut pins), Some(carried)) = (pins, carried) else {
        return old.clone();
    };
    for name in changed(old, carried) {
        match old.get(&name) {
            Some(hash) => pins.insert(name, hash.clone()),
            None => pins.remove(&name),
        };
    }
    pins
}

/// Brings `pins.json` and the older servers' files in `dir` together (the
/// module's docs).
///
/// What does not reach the older servers' files is only logged: the band is
/// served all the same, and the next change or start tries again.
///
/// # Errors
///
/// Fails when a file cannot be read or holds anything but hashes, and when
/// what an older server changed cannot be written to `pins.json`.
pub fn carry(dir: &Path) -> io::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let _alone = alone(dir)?;
    let old = read_old(dir)?;
    let pins = read_pins(dir)?;
    let mut now = pins.clone().unwrap_or_default();
    if let Some(old) = &old {
        // One that cannot be read is as good as none.
        let carried = read::<Hashes>(dir, CARRIED_FILE).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "which PINs an older server changed is not known: its file counts");
            None
        });
        let old = old.hashes();
        now = with_the_old_news(pins.clone(), &old, carried.as_ref());
        if pins.as_ref() != Some(&now) {
            write(dir, PINS_FILE, &now)?;
            let news = changed(&now, &pins.unwrap_or_default()).len();
            tracing::info!(pins = news, "the PINs of an older server are carried over");
        }
    }
    if old.is_none() && now.is_empty() {
        return Ok(());
    }
    log(way_back(dir, &now, old.as_ref()));
    Ok(())
}

/// The lock with which wstack-login changes `pins.json`, so no PIN set by
/// another program at the same time is lost. Dropped, it is open.
fn alone(dir: &Path) -> io::Result<File> {
    let alone = File::open(dir)?;
    alone.lock()?;
    Ok(alone)
}

/// Leaves `pins.json` in the older servers' files, once a PIN was changed
/// here. No older server ran since this one's start, so nothing of theirs is
/// news. The PIN is changed already, so a failure is only logged; the next
/// change or start tries again.
pub fn hand_back(dir: &Path) {
    log(alone(dir).and_then(|_alone| {
        let now = read_pins(dir)?.unwrap_or_default();
        way_back(dir, &now, read_old(dir)?.as_ref())
    }));
}

fn log(way_back: io::Result<()>) {
    if let Err(e) = way_back {
        tracing::error!(
            error = %e,
            "an older server (`deploy.sh --back`) would not know the PINs as they are now"
        );
    }
}

/// Leaves `now` in the older servers' files.
fn way_back(dir: &Path, now: &Hashes, old: Option<&OldFile>) -> io::Result<()> {
    let before = old.map(OldFile::hashes);
    let news = changed(now, before.as_ref().unwrap_or(&Hashes::new()));
    if !news.is_empty() {
        raise_floors(dir, &news)?;
    }
    if before.as_ref() != Some(now) || old.is_some_and(|old| !old.archived.is_empty()) {
        write(dir, PIN_HASHES_FILE, &OldFile::of(now))?;
    }
    if read::<Hashes>(dir, CARRIED_FILE).ok().flatten().as_ref() != Some(now) {
        write(dir, CARRIED_FILE, now)?;
    }
    Ok(())
}

/// An older server takes no token of `names` issued before now. Never lowers
/// a floor.
fn raise_floors(dir: &Path, names: &BTreeSet<String>) -> io::Result<()> {
    let mut floors: BTreeMap<String, u64> = read(dir, TOKEN_FLOOR_FILE)?.unwrap_or_default();
    let now = u64::try_from(iem_core::unix_now()).unwrap_or(0);
    for name in names {
        let floor = floors.entry(name.clone()).or_default();
        *floor = now.max(*floor);
    }
    write(dir, TOKEN_FLOOR_FILE, &floors)
}

#[cfg(test)]
mod tests;
