//! Band data files, schema 3:
//! presets, snapshots and customizations keyed by the engine's stable ids
//! instead of REAPER track indices. The server reads and writes them. Schema 3: sources
//! are inputs or heard mixes, group faders are keyed by group.

use std::collections::BTreeMap;

use iem_engine_proto::pan_law::{Law, Named};
use iem_engine_proto::{Eq as EqSettings, GroupId, InputId, Source};
use serde::{Deserialize, Serialize};

pub const SCHEMA: u32 = 3;
pub const PRESETS_FORMAT: &str = "iemmixer-presets";
pub const SNAPSHOTS_FORMAT: &str = "iemmixer-snapshots";
pub const CUSTOMIZATION_FORMAT: &str = "iemmixer-customization";
/// Presets per member (F13).
pub const MAX_PRESETS: usize = 20;
/// History entries per member; the oldest unpinned ones are pruned (F14).
pub const MAX_SNAPSHOTS: usize = 50;

/// The volumes of `sends`, written for `law`, for constant power.
fn move_over(law: Named, sends: &mut [MixSend]) {
    for send in sends {
        send.gain_db = law.gain_db(send.gain_db, send.pan);
    }
}

/// One source's level in a member's mix: an input (grouped or not) or a mix
/// it hears, in dB (≤ −150 = off) and pan −1…1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixSend {
    pub src: Source,
    #[serde(default)]
    pub gain_db: f64,
    #[serde(default)]
    pub pan: f64,
    #[serde(default)]
    pub muted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub name: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub sends: Vec<MixSend>,
    /// The member's group strips (the stems fader), in dB.
    pub groups: BTreeMap<GroupId, f64>,
    /// Input EQ saved with the preset: metadata, never applied (Q2).
    pub input_eq: BTreeMap<InputId, EqSettings>,
    /// Imported from a renamed member (D8): shown read-only.
    pub archived: bool,
    /// The predecessor member id an archived entry came from.
    pub legacy_member: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub timestamp: i64,
    pub label: String,
    pub pinned: bool,
    pub sends: Vec<MixSend>,
    pub groups: BTreeMap<GroupId, f64>,
    /// Input EQ saved with the snapshot: metadata, never applied (Q2).
    pub input_eq: BTreeMap<InputId, EqSettings>,
    pub archived: bool,
    pub legacy_member: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredPresets")]
pub struct PresetFile {
    pub format: String,
    pub schema: u32,
    pub member: String,
    /// What the volumes are for; those of a file without it are moved over
    /// as it is read (#186).
    pub pan_law: Law,
    pub presets: Vec<Preset>,
}

/// A [`PresetFile`] as it is on the disk.
#[derive(Default, Deserialize)]
#[serde(default)]
struct StoredPresets {
    format: String,
    schema: u32,
    member: String,
    pan_law: Named,
    presets: Vec<Preset>,
}

impl From<StoredPresets> for PresetFile {
    fn from(stored: StoredPresets) -> Self {
        let mut presets = stored.presets;
        presets
            .iter_mut()
            .for_each(|p| move_over(stored.pan_law, &mut p.sends));
        Self {
            format: stored.format,
            schema: stored.schema,
            member: stored.member,
            pan_law: Law::ConstantPower,
            presets,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredSnapshots")]
pub struct SnapshotFile {
    pub format: String,
    pub schema: u32,
    pub member: String,
    /// What the volumes are for; those of a file without it are moved over
    /// as it is read (#186).
    pub pan_law: Law,
    pub snapshots: Vec<Snapshot>,
}

/// A [`SnapshotFile`] as it is on the disk.
#[derive(Default, Deserialize)]
#[serde(default)]
struct StoredSnapshots {
    format: String,
    schema: u32,
    member: String,
    pan_law: Named,
    snapshots: Vec<Snapshot>,
}

impl From<StoredSnapshots> for SnapshotFile {
    fn from(stored: StoredSnapshots) -> Self {
        let mut snapshots = stored.snapshots;
        snapshots
            .iter_mut()
            .for_each(|p| move_over(stored.pan_law, &mut p.sends));
        Self {
            format: stored.format,
            schema: stored.schema,
            member: stored.member,
            pan_law: Law::ConstantPower,
            snapshots,
        }
    }
}

/// Per-member channel pins and hides (the predecessor's customizations).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomizationFile {
    pub format: String,
    pub schema: u32,
    pub member: String,
    pub pinned: Vec<Source>,
    pub hidden: Vec<Source>,
}

impl PresetFile {
    pub fn new(member: impl Into<String>, presets: Vec<Preset>) -> Self {
        Self {
            format: PRESETS_FORMAT.into(),
            schema: SCHEMA,
            member: member.into(),
            pan_law: Law::ConstantPower,
            presets,
        }
    }
}

impl SnapshotFile {
    pub fn new(member: impl Into<String>, snapshots: Vec<Snapshot>) -> Self {
        Self {
            format: SNAPSHOTS_FORMAT.into(),
            schema: SCHEMA,
            member: member.into(),
            pan_law: Law::ConstantPower,
            snapshots,
        }
    }
}

impl CustomizationFile {
    pub fn new(member: impl Into<String>, pinned: Vec<Source>, hidden: Vec<Source>) -> Self {
        Self {
            format: CUSTOMIZATION_FORMAT.into(),
            schema: SCHEMA,
            member: member.into(),
            pinned,
            hidden,
        }
    }
}

/// A preset in the list the UI shows (`GET /api/presets/{member}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresetInfo {
    pub name: String,
    /// Levels the preset holds.
    pub channel_count: usize,
    pub created_at: i64,
    pub updated_at: i64,
    /// Imported from a renamed member (D8): loadable, never changed.
    #[serde(default)]
    pub archived: bool,
}

/// A history entry in the list the UI shows (`GET /api/snapshots/{member}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub timestamp: i64,
    pub label: String,
    pub pinned: bool,
    pub channel_count: usize,
    #[serde(default)]
    pub archived: bool,
}

impl From<&Preset> for PresetInfo {
    fn from(p: &Preset) -> Self {
        Self {
            name: p.name.clone(),
            channel_count: p.sends.len(),
            created_at: p.created_at,
            updated_at: p.updated_at,
            archived: p.archived,
        }
    }
}

impl From<&Snapshot> for SnapshotInfo {
    fn from(s: &Snapshot) -> Self {
        Self {
            timestamp: s.timestamp,
            label: s.label.clone(),
            pinned: s.pinned,
            channel_count: s.sends.len(),
            archived: s.archived,
        }
    }
}

#[cfg(test)]
mod tests {
    use iem_engine_proto::MixId;

    use super::*;

    #[test]
    fn files_round_trip_through_json_with_their_headers() {
        let send = MixSend {
            src: Source::Input(InputId::new("mic1")),
            gain_db: -6.5,
            pan: 0.5,
            muted: true,
        };
        let mut eq = BTreeMap::new();
        eq.insert(InputId::new("mic1"), EqSettings::default());
        let mut groups = BTreeMap::new();
        groups.insert(GroupId::new("stems"), -3.0);
        let preset = Preset {
            name: "p".into(),
            created_at: 1,
            updated_at: 2,
            sends: vec![send.clone()],
            groups,
            input_eq: eq,
            archived: true,
            legacy_member: Some("old".into()),
        };
        let file = PresetFile::new("member1", vec![preset]);
        let json = serde_json::to_string(&file).unwrap();
        assert!(json.starts_with(r#"{"format":"iemmixer-presets","schema":3,"member":"member1""#));
        assert!(json.contains(r#""input_eq":{"mic1":{"#), "{json}");
        assert!(json.contains(r#""groups":{"stems":-3.0}"#), "{json}");
        assert_eq!(serde_json::from_str::<PresetFile>(&json).unwrap(), file);
        let snap = SnapshotFile::new(
            "member1",
            vec![Snapshot {
                timestamp: 5,
                label: "auto".into(),
                sends: vec![send],
                ..Snapshot::default()
            }],
        );
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains(r#""format":"iemmixer-snapshots""#));
        assert_eq!(serde_json::from_str::<SnapshotFile>(&json).unwrap(), snap);
        let c = CustomizationFile::new(
            "member1",
            vec![Source::Mix(MixId::new("member2"))],
            vec![Source::Input(InputId::new("keys"))],
        );
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains(r#""pinned":[{"mix":"member2"}]"#), "{json}");
        assert_eq!(serde_json::from_str::<CustomizationFile>(&json).unwrap(), c);
    }

    #[test]
    fn a_file_from_before_is_moved_over_once() {
        let send = r#"{"src":{"input":"mic1"},"gain_db":0.0,"pan":1.0,"muted":false}"#;
        let side = -10.0 * 2f64.log10();
        let old = format!(
            r#"{{"format":"iemmixer-presets","schema":3,"member":"a","presets":[{{"name":"p","sends":[{send}]}}]}}"#
        );
        let file: PresetFile = serde_json::from_str(&old).unwrap();
        assert!((file.presets[0].sends[0].gain_db - side).abs() < 1e-12);
        let json = serde_json::to_string(&file).unwrap();
        assert!(json.contains(r#""pan_law":"constant_power""#), "{json}");
        assert_eq!(serde_json::from_str::<PresetFile>(&json).unwrap(), file);

        let old = format!(
            r#"{{"format":"iemmixer-snapshots","schema":3,"member":"a","snapshots":[{{"sends":[{send}]}}]}}"#
        );
        let file: SnapshotFile = serde_json::from_str(&old).unwrap();
        assert!((file.snapshots[0].sends[0].gain_db - side).abs() < 1e-12);
        let json = serde_json::to_string(&file).unwrap();
        assert!(json.contains(r#""pan_law":"constant_power""#), "{json}");
        assert_eq!(serde_json::from_str::<SnapshotFile>(&json).unwrap(), file);
    }

    #[test]
    fn list_entries_count_the_levels_and_carry_the_archive_flag() {
        let send = MixSend {
            src: Source::Input(InputId::new("mic1")),
            gain_db: 0.0,
            pan: 0.0,
            muted: false,
        };
        let p = Preset {
            name: "x".into(),
            created_at: 1,
            updated_at: 2,
            sends: vec![send.clone(), send.clone()],
            archived: true,
            ..Preset::default()
        };
        assert_eq!(
            PresetInfo::from(&p),
            PresetInfo {
                name: "x".into(),
                channel_count: 2,
                created_at: 1,
                updated_at: 2,
                archived: true
            }
        );
        let s = Snapshot {
            timestamp: 9,
            label: "auto".into(),
            pinned: true,
            sends: vec![send],
            ..Snapshot::default()
        };
        assert_eq!(
            SnapshotInfo::from(&s),
            SnapshotInfo {
                timestamp: 9,
                label: "auto".into(),
                pinned: true,
                channel_count: 1,
                archived: false
            }
        );
        assert_eq!((MAX_PRESETS, MAX_SNAPSHOTS), (20, 50));
    }

    #[test]
    fn readers_default_missing_fields_and_ignore_unknown_ones() {
        let p: Preset = serde_json::from_str(r#"{"name":"x","future":1}"#).unwrap();
        assert_eq!(p.name, "x");
        assert!(p.sends.is_empty() && !p.archived && p.groups.is_empty());
        let s: MixSend = serde_json::from_str(r#"{"src":{"input":"mic1"}}"#).unwrap();
        assert_eq!((s.gain_db, s.pan, s.muted), (0.0, 0.0, false));
    }
}
