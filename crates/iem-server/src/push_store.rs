//! Push subscription persistence for Web Push notifications (reaperiem#133)

use serde::{Deserialize, Serialize};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use wstack_push::{Device, Keys};

/// The engineer's subscriptions, next to the site file.
const FILE: &str = "push_subscriptions.json";
/// Present once the one-time cleanup of [`PushStore::load`] has run.
const MARKER: &str = "push_subs_v2_migrated";

/// `e`, of the same kind, naming `path`.
fn at(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// A device as it stands in the file: the keys beside the address. The
/// version in the other slot reads the same file.
#[derive(Serialize, Deserialize)]
struct Row {
    endpoint: String,
    p256dh: String,
    auth: String,
}

impl From<Row> for Device {
    fn from(row: Row) -> Self {
        let (p256dh, auth) = (row.p256dh, row.auth);
        Self {
            endpoint: row.endpoint,
            keys: Keys { p256dh, auth },
        }
    }
}

impl From<&Device> for Row {
    fn from(device: &Device) -> Self {
        Self {
            endpoint: device.endpoint.clone(),
            p256dh: device.keys.p256dh.clone(),
            auth: device.keys.auth.clone(),
        }
    }
}

fn parse(text: &str) -> serde_json::Result<Vec<Device>> {
    let rows: Vec<Row> = serde_json::from_str(text)?;
    Ok(rows.into_iter().map(Device::from).collect())
}

pub struct PushStore {
    devices: Vec<Device>,
    path: PathBuf,
}

impl PushStore {
    /// Load the push-subscription store from disk. On first start after the
    /// 1.164.0 deploy, migrates the store by wiping any orphan subscriptions
    /// left over from before the unsubscribe-on-logout fix (reaperiem#188). The
    /// migration is gated by a marker file `push_subs_v2_migrated` and runs
    /// at most once per host.
    pub fn load(config_dir: &Path) -> Self {
        let path = config_dir.join(FILE);
        let marker_path = config_dir.join(MARKER);

        let migrate = !marker_path.exists();

        let devices = if migrate {
            // Wipe any existing orphan subscriptions then write a clean file.
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = crate::atomic_write(&path, "[]");
            // Best-effort marker creation; failure is logged but non-fatal —
            // worst case the migration runs again on the next start (still
            // safe — the store is already empty).
            // Synced with its name (#155): a marker a power cut takes back
            // would wipe the engineer's devices at the next start.
            if let Err(e) = crate::atomic_write(&marker_path, "") {
                eprintln!(
                    "WARN: push_store: failed to write migration marker {}: {}",
                    marker_path.display(),
                    e
                );
            }
            Vec::new()
        } else if path.exists() {
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| parse(&s).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        Self { devices, path }
    }

    /// The subscriptions [`PushStore::load`] would find, without its write
    /// (notify mode only reads): none before the one-time cleanup ran (no
    /// marker: the server's first start empties the list), none without the
    /// file. A marker or file that cannot be read, or a file that cannot be
    /// parsed, is an error, never taken for "none".
    pub fn read(config_dir: &Path) -> io::Result<Vec<Device>> {
        let marker = config_dir.join(MARKER);
        match marker.try_exists() {
            Ok(true) => {}
            Ok(false) => return Ok(Vec::new()),
            Err(e) => return Err(at(&marker, e)),
        }
        let path = config_dir.join(FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                parse(&text).map_err(|e| at(&path, io::Error::new(ErrorKind::InvalidData, e)))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(at(&path, e)),
        }
    }

    pub fn all(&self) -> &[Device] {
        &self.devices
    }

    /// Keeps a device; one that is there already (by its address) is replaced.
    pub fn add(&mut self, device: Device) -> Result<(), std::io::Error> {
        match (self.devices.iter_mut()).find(|d| d.endpoint == device.endpoint) {
            Some(there) => *there = device,
            None => self.devices.push(device),
        }
        self.save()
    }

    /// Forgets the devices with these addresses.
    pub fn remove(&mut self, endpoints: &[String]) {
        self.devices.retain(|d| !endpoints.contains(&d.endpoint));
        if let Err(e) = self.save() {
            tracing::warn!("the list of the engineer's devices was not written: {e}");
        }
    }

    fn save(&self) -> Result<(), std::io::Error> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let rows: Vec<Row> = self.devices.iter().map(Row::from).collect();
        let json = serde_json::to_string_pretty(&rows).map_err(std::io::Error::other)?;
        crate::atomic_write(&self.path, &json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(endpoint: &str, p256dh: &str) -> Device {
        let (p256dh, auth) = (p256dh.into(), "a".into());
        Device {
            endpoint: endpoint.into(),
            keys: Keys { p256dh, auth },
        }
    }

    /// One device as the file holds it, in this version and the one before.
    fn on_disk(endpoint: &str) -> String {
        serde_json::json!([{"endpoint": endpoint, "p256dh": "k", "auth": "a"}]).to_string()
    }

    /// #207: what this version writes, the one before reads (a rollback must
    /// not lose the engineer's devices), and the other way round.
    #[test]
    fn the_file_keeps_its_form() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PushStore::load(dir.path());
        store.add(device("https://push.example/1", "k")).unwrap();
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        let json = |t: &str| serde_json::from_str::<serde_json::Value>(t).unwrap();
        assert_eq!(json(&text), json(&on_disk("https://push.example/1")));
    }

    /// #155: the migration marker reaches the disk (synced, its directory
    /// too): a lost marker would wipe the engineer's devices at the next start.
    #[test]
    fn the_migration_marker_is_made_durable() {
        let dir = tempfile::tempdir().unwrap();
        crate::durable::record::take();
        let _ = PushStore::load(dir.path());
        assert!(dir.path().join(MARKER).exists());
        assert!(
            crate::durable::record::take().contains(&dir.path().join(MARKER)),
            "the marker's name was not synced"
        );
    }

    #[test]
    fn test_push_store_crud() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PushStore::load(dir.path());
        assert!(store.all().is_empty());

        let address = "https://fcm.googleapis.com/fcm/send/abc123";
        store.add(device(address, "BPK_key")).unwrap();
        assert_eq!(store.all().len(), 1);

        // Dedup by endpoint
        store.add(device(address, "new_key")).unwrap();
        assert_eq!(store.all(), [device(address, "new_key")]);

        store.remove(&[address.into()]);
        assert!(store.all().is_empty());
    }

    #[test]
    fn test_push_store_persistence() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut store = PushStore::load(dir.path());
            store
                .add(device("https://example.com/push/1", "key1"))
                .unwrap();
        }
        let store = PushStore::load(dir.path());
        assert_eq!(store.all().len(), 1);
        assert_eq!(store.all()[0].endpoint, "https://example.com/push/1");
    }

    #[test]
    fn test_migration_runs_when_marker_missing_and_file_has_data() {
        let dir = tempfile::tempdir().unwrap();
        // Pre-seed the store with an orphan subscription as if from before the fix.
        let pre = on_disk("https://orphan.example/push/abc");
        std::fs::write(dir.path().join("push_subscriptions.json"), &pre).unwrap();
        assert!(!dir.path().join("push_subs_v2_migrated").exists());

        let store = PushStore::load(dir.path());

        // Subscriptions wiped, marker created, file rewritten as `[]`.
        assert!(store.all().is_empty(), "subscriptions should be wiped");
        assert!(
            dir.path().join("push_subs_v2_migrated").exists(),
            "marker file must be created"
        );
        let on_disk = std::fs::read_to_string(dir.path().join("push_subscriptions.json")).unwrap();
        assert_eq!(on_disk.trim(), "[]");
    }

    #[test]
    fn test_migration_runs_when_marker_missing_and_file_absent() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!dir.path().join("push_subscriptions.json").exists());
        assert!(!dir.path().join("push_subs_v2_migrated").exists());

        let store = PushStore::load(dir.path());

        assert!(store.all().is_empty());
        assert!(dir.path().join("push_subs_v2_migrated").exists());
        // File written by migration as empty array.
        let on_disk = std::fs::read_to_string(dir.path().join("push_subscriptions.json")).unwrap();
        assert_eq!(on_disk.trim(), "[]");
    }

    #[test]
    fn test_migration_skipped_when_marker_present() {
        let dir = tempfile::tempdir().unwrap();
        // Marker pre-created — migration must NOT run.
        std::fs::write(dir.path().join("push_subs_v2_migrated"), b"").unwrap();
        // Pre-existing valid subscription must be preserved.
        let pre = on_disk("https://legit.example/push/xyz");
        std::fs::write(dir.path().join("push_subscriptions.json"), &pre).unwrap();

        let store = PushStore::load(dir.path());

        assert_eq!(store.all().len(), 1);
        assert_eq!(store.all()[0].endpoint, "https://legit.example/push/xyz");
    }

    /// Notify mode's view of the store (the alarm unit's notices go to these
    /// subscriptions, #9 2026-09-28): what `load` would find, nothing written.
    #[test]
    fn read_finds_what_load_would_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (file, marker) = (dir.path().join(FILE), dir.path().join(MARKER));
        let sub = device("https://push.example/engineer", "k");
        let one = on_disk(&sub.endpoint);
        // Nothing at all: none, and neither marker nor file is made.
        assert!(PushStore::read(dir.path()).unwrap().is_empty());
        assert!(!marker.exists());
        assert!(!file.exists());
        // A list without the marker is emptied by the server's first start:
        // none, and the list stays as it is.
        std::fs::write(&file, &one).unwrap();
        assert!(PushStore::read(dir.path()).unwrap().is_empty());
        assert!(!marker.exists());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), one);
        // With the marker: the list, as `load` finds it.
        std::fs::write(&marker, b"").unwrap();
        assert_eq!(PushStore::read(dir.path()).unwrap(), vec![sub.clone()]);
        assert_eq!(PushStore::load(dir.path()).all(), [sub]);
        // The marker without the file: none, and neither is touched.
        std::fs::remove_file(&file).unwrap();
        assert!(PushStore::read(dir.path()).unwrap().is_empty());
        assert!(!file.exists());
        assert!(marker.exists());
    }

    #[test]
    fn read_never_takes_an_unreadable_list_for_none() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::fs::write(dir.path().join(MARKER), b"").unwrap();
        std::fs::write(&file, "[oops").unwrap();
        let err = PushStore::read(dir.path()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains(FILE), "{err}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "[oops");
        // Something that is not a readable file is an error too.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(PushStore::read(dir.path()).is_err());
    }
}
