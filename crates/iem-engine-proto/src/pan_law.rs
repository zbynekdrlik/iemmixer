//! The pan law a file's volumes are written for (#186).
//!
//! Before 3.4.0 a sound at a side was up to 3 dB quieter at the same volume
//! than the constant-power law makes it (REAPER's law). A file with volumes
//! and pans names its law since; one that names none is from before, and its
//! volumes are moved over as it is read, so that it sounds the same. What is
//! in memory is always for constant power, and [`Law`] is written with it: so
//! a volume is moved once, however often its file is read and written.

use serde::{Deserialize, Serialize};

use crate::state::{DB_OFF, Level, MixState};
use crate::{InputId, InputState, Mix, MixId};
use std::collections::BTreeMap;

/// Written with every state and band file: its volumes are for constant power.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub enum Law {
    #[default]
    #[serde(rename = "constant_power")]
    ConstantPower,
}

/// The law a file names. Another one than these is refused: its volumes would
/// sound wrong.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Named {
    /// Not named: from before.
    #[default]
    #[serde(skip)]
    Before,
    ConstantPower,
}

impl Named {
    /// The volume that sounds at `pan` as `gain_db` does on this law.
    pub fn gain_db(self, gain_db: f64, pan: f64) -> f64 {
        // Off stays off, and what is no number stays for the caps.
        if self == Self::ConstantPower || !gain_db.is_finite() || gain_db <= DB_OFF {
            return gain_db;
        }
        gain_db + 20.0 * astack_pan::reaper::to_constant_power(pan).log10()
    }
}

/// A [`MixState`] as a file has it.
#[derive(Deserialize)]
#[serde(default)]
#[derive(Default)]
pub(crate) struct Stored {
    pan_law: Named,
    inputs: BTreeMap<InputId, InputState>,
    mixes: BTreeMap<MixId, Mix>,
}

impl From<Stored> for MixState {
    fn from(stored: Stored) -> Self {
        let Stored {
            pan_law,
            inputs,
            mut mixes,
        } = stored;
        let level = |l: &mut Level| l.gain_db = pan_law.gain_db(l.gain_db, l.pan);
        for mix in mixes.values_mut() {
            mix.inputs.values_mut().for_each(level);
            mix.mixes.values_mut().for_each(level);
        }
        Self {
            pan_law: Law::ConstantPower,
            inputs,
            mixes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_to_lin;
    use astack_pan::{constant_power, reaper};

    /// A state with one input at `gain_db` and `pan`, as the versions before
    /// wrote it, and the same heard as a mix.
    fn before(gain_db: f64, pan: f64) -> String {
        format!(
            r#"{{"inputs":{{}},"mixes":{{"m":{{"inputs":{{"a":{{"gain_db":{gain_db},"pan":{pan},"muted":false}}}},"mixes":{{"n":{{"gain_db":{gain_db},"pan":{pan},"muted":true}}}}}}}}}}"#
        )
    }

    fn levels(s: &MixState) -> [Level; 2] {
        let mix = &s.mixes[&MixId::new("m")];
        [mix.inputs[&InputId::new("a")], mix.mixes[&MixId::new("n")]]
    }

    #[test]
    fn a_state_from_before_sounds_the_same_and_is_moved_once() {
        for step in -100..=100 {
            let pan = f64::from(step) / 100.0;
            for gain_db in [-140.0, -60.0, -6.5, 0.0, 12.0] {
                let read: MixState = serde_json::from_str(&before(gain_db, pan)).unwrap();
                let (l, r) = reaper::gains(pan);
                let old = db_to_lin(gain_db);
                for (level, muted) in levels(&read).into_iter().zip([false, true]) {
                    let (nl, nr) = constant_power::gains(pan);
                    let new = db_to_lin(level.gain_db);
                    assert!((new * nl - old * l).abs() < 1e-12, "{gain_db} at {pan}");
                    assert!((new * nr - old * r).abs() < 1e-12, "{gain_db} at {pan}");
                    assert_eq!((level.pan, level.muted), (pan, muted));
                }
                let written = serde_json::to_string(&read).unwrap();
                assert!(written.contains(r#""pan_law":"constant_power""#));
                assert_eq!(serde_json::from_str::<MixState>(&written).unwrap(), read);
            }
        }
    }

    #[test]
    fn off_stays_off_and_the_middle_stays() {
        let read = |gain_db, pan| levels(&serde_json::from_str(&before(gain_db, pan)).unwrap());
        assert_eq!(read(DB_OFF, 1.0)[0].gain_db, DB_OFF);
        assert_eq!(read(-200.0, -1.0)[1].gain_db, -200.0);
        assert_eq!(read(-6.5, 0.0)[0].gain_db, -6.5);
        assert!((read(0.0, 1.0)[0].gain_db + 10.0 * 2f64.log10()).abs() < 1e-12);
        assert!(Named::Before.gain_db(f64::NAN, 1.0).is_nan());
    }

    #[test]
    fn an_unknown_law_is_refused() {
        assert!(serde_json::from_str::<MixState>(r#"{"pan_law":"linear"}"#).is_err());
        assert!(serde_json::from_str::<MixState>(r#"{"pan_law":"before"}"#).is_err());
    }
}
