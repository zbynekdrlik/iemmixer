//! The mix fields a change touches, named as the audit log names them, and
//! their values read from the engine's state (#153).
//!
//! A control is named with engine ids: `level/<mix>/<source>/gain_db|pan|muted`,
//! `mix/<mix>/volume_db|muted|eq|limiter_enabled|limit_db`,
//! `group/<mix>/<group>/gain_db|muted|eq`, `input/<input>/trim_db|muted|processing|eq`
//! and `solo/<mix>`. Values are the engine's: dB, pan −1…1, an EQ as its JSON,
//! a solo as its list of source ids. A field the state does not hold yet reads
//! `null`.

use iem_engine_proto::{Cmd, EqTarget, GroupId, InputId, MixId, MixState, Source, Transient};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LevelField {
    Gain,
    Pan,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OutField {
    Volume,
    Muted,
    Eq,
    LimiterEnabled,
    LimitDb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GroupField {
    Gain,
    Muted,
    Eq,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum InputField {
    Trim,
    Muted,
    Processing,
    Eq,
}

/// One field of the mix state (or a mix's solo).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Level(MixId, Source, LevelField),
    Out(MixId, OutField),
    Group(MixId, GroupId, GroupField),
    Input(InputId, InputField),
    Solo(MixId),
}

impl Key {
    /// The control's name in the log.
    pub fn control(&self) -> String {
        match self {
            Self::Level(mix, source, f) => {
                let f = match f {
                    LevelField::Gain => "gain_db",
                    LevelField::Pan => "pan",
                    LevelField::Muted => "muted",
                };
                format!("level/{mix}/{source}/{f}")
            }
            Self::Out(mix, f) => {
                let f = match f {
                    OutField::Volume => "volume_db",
                    OutField::Muted => "muted",
                    OutField::Eq => "eq",
                    OutField::LimiterEnabled => "limiter_enabled",
                    OutField::LimitDb => "limit_db",
                };
                format!("mix/{mix}/{f}")
            }
            Self::Group(mix, group, f) => {
                let f = match f {
                    GroupField::Gain => "gain_db",
                    GroupField::Muted => "muted",
                    GroupField::Eq => "eq",
                };
                format!("group/{mix}/{group}/{f}")
            }
            Self::Input(input, f) => {
                let f = match f {
                    InputField::Trim => "trim_db",
                    InputField::Muted => "muted",
                    InputField::Processing => "processing",
                    InputField::Eq => "eq",
                };
                format!("input/{input}/{f}")
            }
            Self::Solo(mix) => format!("solo/{mix}"),
        }
    }

    /// The mix the field belongs to (`None`: an input, in every mix).
    pub fn mix(&self) -> Option<&MixId> {
        match self {
            Self::Level(mix, ..) | Self::Out(mix, _) | Self::Group(mix, ..) | Self::Solo(mix) => {
                Some(mix)
            }
            Self::Input(..) => None,
        }
    }

    /// The field's value in `state` (`null` when the state has no such entity).
    pub fn read(&self, state: &MixState, transient: &Transient) -> Value {
        let v =
            match self {
                Self::Level(mix, source, f) => state
                    .mixes
                    .get(mix)
                    .and_then(|m| m.level(source))
                    .map(|l| match f {
                        LevelField::Gain => Value::from(l.gain_db),
                        LevelField::Pan => Value::from(l.pan),
                        LevelField::Muted => Value::from(l.muted),
                    }),
                Self::Out(mix, f) => state.mixes.get(mix).map(|m| match f {
                    OutField::Volume => Value::from(m.out.volume_db),
                    OutField::Muted => Value::from(m.out.muted),
                    OutField::Eq => to_value(&m.out.eq),
                    OutField::LimiterEnabled => Value::from(m.out.limiter.enabled),
                    OutField::LimitDb => Value::from(m.out.limiter.limit_db),
                }),
                Self::Group(mix, group, f) => state
                    .mixes
                    .get(mix)
                    .and_then(|m| m.groups.get(group))
                    .map(|g| match f {
                        GroupField::Gain => Value::from(g.gain_db),
                        GroupField::Muted => Value::from(g.muted),
                        GroupField::Eq => to_value(&g.eq),
                    }),
                Self::Input(input, f) => state.inputs.get(input).map(|i| match f {
                    InputField::Trim => Value::from(i.trim_db),
                    InputField::Muted => Value::from(i.muted),
                    InputField::Processing => Value::from(i.processing),
                    InputField::Eq => to_value(&i.eq),
                }),
                Self::Solo(mix) => Some(Value::from(
                    transient
                        .solo
                        .iter()
                        .find(|s| &s.mix == mix)
                        .map(|s| s.sources.iter().map(ToString::to_string).collect())
                        .unwrap_or_else(Vec::<String>::new),
                )),
            };
        v.unwrap_or(Value::Null)
    }
}

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

/// The fields `cmds` set, each once, in order. Commands that set no mix
/// field (listen, statistics resets, pings, imports) add none: an import is
/// compared whole ([`state_keys`]).
pub fn touched(cmds: &[Cmd]) -> Vec<Key> {
    let mut keys = Vec::new();
    for c in cmds {
        add(c, &mut keys);
    }
    keys
}

fn push(keys: &mut Vec<Key>, k: Key) {
    if !keys.contains(&k) {
        keys.push(k);
    }
}

fn add(cmd: &Cmd, keys: &mut Vec<Key>) {
    match cmd {
        Cmd::SetLevel {
            mix,
            source,
            gain_db,
            pan,
            muted,
        } => {
            for (set, f) in [
                (gain_db.is_some(), LevelField::Gain),
                (pan.is_some(), LevelField::Pan),
                (muted.is_some(), LevelField::Muted),
            ] {
                if set {
                    push(keys, Key::Level(mix.clone(), source.clone(), f));
                }
            }
        }
        Cmd::SetMix {
            mix,
            volume_db,
            muted,
        } => {
            if volume_db.is_some() {
                push(keys, Key::Out(mix.clone(), OutField::Volume));
            }
            if muted.is_some() {
                push(keys, Key::Out(mix.clone(), OutField::Muted));
            }
        }
        Cmd::SetGroup {
            mix,
            group,
            gain_db,
            muted,
        } => {
            if gain_db.is_some() {
                push(
                    keys,
                    Key::Group(mix.clone(), group.clone(), GroupField::Gain),
                );
            }
            if muted.is_some() {
                push(
                    keys,
                    Key::Group(mix.clone(), group.clone(), GroupField::Muted),
                );
            }
        }
        Cmd::SetEq { target, .. } => push(
            keys,
            match target {
                EqTarget::Input(i) => Key::Input(i.clone(), InputField::Eq),
                EqTarget::Mix(m) => Key::Out(m.clone(), OutField::Eq),
                EqTarget::Group { mix, group } => {
                    Key::Group(mix.clone(), group.clone(), GroupField::Eq)
                }
            },
        ),
        Cmd::SetLimiter {
            mix,
            enabled,
            limit_db,
        } => {
            if enabled.is_some() {
                push(keys, Key::Out(mix.clone(), OutField::LimiterEnabled));
            }
            if limit_db.is_some() {
                push(keys, Key::Out(mix.clone(), OutField::LimitDb));
            }
        }
        Cmd::SetInput {
            input,
            trim_db,
            muted,
            processing,
        } => {
            for (set, f) in [
                (trim_db.is_some(), InputField::Trim),
                (muted.is_some(), InputField::Muted),
                (processing.is_some(), InputField::Processing),
            ] {
                if set {
                    push(keys, Key::Input(input.clone(), f));
                }
            }
        }
        Cmd::SetSolo { mix, .. } => push(keys, Key::Solo(mix.clone())),
        Cmd::Batch { ops } => {
            for op in ops {
                add(op, keys);
            }
        }
        // No mix setting: listen, statistics, test signals, the engine's
        // own state and life. An import is compared whole (`diff`). A new
        // command must be placed here or above.
        Cmd::ResetLimiterStats { .. }
        | Cmd::StartListen { .. }
        | Cmd::StopListen { .. }
        | Cmd::StartTestSignal { .. }
        | Cmd::StopTestSignal
        | Cmd::HilTestSignal { .. }
        | Cmd::ImportState { .. }
        | Cmd::GetState
        | Cmd::GetTopology
        | Cmd::SaveNow
        | Cmd::Shutdown
        | Cmd::InjectFault
        | Cmd::Ping
        | Cmd::Arm => {}
    }
}

/// Every persisted field `state` holds (no solo: an import keeps it).
pub fn state_keys(state: &MixState, keys: &mut std::collections::BTreeSet<Key>) {
    for id in state.inputs.keys() {
        for f in [
            InputField::Trim,
            InputField::Muted,
            InputField::Processing,
            InputField::Eq,
        ] {
            keys.insert(Key::Input(id.clone(), f));
        }
    }
    for (mix, m) in &state.mixes {
        for f in [
            OutField::Volume,
            OutField::Muted,
            OutField::Eq,
            OutField::LimiterEnabled,
            OutField::LimitDb,
        ] {
            keys.insert(Key::Out(mix.clone(), f));
        }
        let sources = m
            .inputs
            .keys()
            .map(|i| Source::Input(i.clone()))
            .chain(m.mixes.keys().map(|x| Source::Mix(x.clone())));
        for s in sources {
            for f in [LevelField::Gain, LevelField::Pan, LevelField::Muted] {
                keys.insert(Key::Level(mix.clone(), s.clone(), f));
            }
        }
        for g in m.groups.keys() {
            for f in [GroupField::Gain, GroupField::Muted, GroupField::Eq] {
                keys.insert(Key::Group(mix.clone(), g.clone(), f));
            }
        }
    }
}

/// Every field that differs between `before` and `after`, with both values.
pub fn diff(before: &MixState, after: &MixState) -> Vec<(Key, Value, Value)> {
    let mut keys = std::collections::BTreeSet::new();
    state_keys(before, &mut keys);
    state_keys(after, &mut keys);
    let none = Transient::default();
    keys.into_iter()
        .filter_map(|k| {
            let old = k.read(before, &none);
            let new = k.read(after, &none);
            (old != new).then_some((k, old, new))
        })
        .collect()
}
