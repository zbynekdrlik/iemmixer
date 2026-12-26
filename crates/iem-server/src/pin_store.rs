//! Whose PIN is whose: `wstack_login::Pins` in `<config dir>/secrets/`
//! (`pins.json`, a name → argon2id hash), where the engineer is one name
//! among the others ([`ENGINEER_ID`]). For one release each change also goes
//! to the files of the servers before it ([`crate::old_pins`], #189).

use std::io;
use std::path::{Path, PathBuf};

use wstack_login::{PEPPER, PinError, Pins};

use crate::old_pins;

/// The PINs' file inside the secrets directory.
pub const PINS_FILE: &str = "pins.json";
/// Member id of the engineer; its PIN is the engineer PIN.
pub const ENGINEER_ID: &str = "engineer";
/// PIN length: the login's keypad sends at the fourth digit.
pub const PIN_LEN: usize = 4;

/// Whether `pin` is exactly [`PIN_LEN`] ASCII digits.
pub fn is_valid_pin_format(pin: &str) -> bool {
    pin.len() == PIN_LEN && pin.bytes().all(|b| b.is_ascii_digit())
}

/// The PINs, to set and to remove them. The login looks at them by itself
/// (`wstack_login::Login`), so a change counts at once and ends the logins
/// made with the PIN before.
#[derive(Debug)]
pub struct PinStore {
    pins: Pins,
    dir: PathBuf,
}

impl PinStore {
    /// Those of `secrets_dir`, once the files of an older server are carried
    /// over ([`old_pins::carry`]). A file that cannot be read, or that holds
    /// anything but argon2id hashes, is an error.
    pub fn load(secrets_dir: &Path, pepper: [u8; PEPPER]) -> io::Result<Self> {
        old_pins::carry(secrets_dir)?;
        let pins = Pins::new(secrets_dir, Some(pepper));
        pins.names()?;
        Ok(Self {
            pins,
            dir: secrets_dir.to_path_buf(),
        })
    }

    /// Makes `pin` the one of `name` (a member's id or [`ENGINEER_ID`]).
    pub fn set(&self, name: &str, pin: &str) -> Result<(), PinError> {
        iem_core::config::validate_member_id(name)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        if !is_valid_pin_format(pin) {
            return Err(PinError::Digits);
        }
        self.pins.set(name, pin)?;
        old_pins::hand_back(&self.dir);
        Ok(())
    }

    /// Deletes a member's PIN (#58: a person the roster removes is removed,
    /// nothing of theirs kept). `false` when there is none (nothing is
    /// written).
    pub fn remove_member(&self, member_id: &str) -> io::Result<bool> {
        iem_core::config::validate_member_id(member_id)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        if member_id == ENGINEER_ID {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the engineer is no member to remove",
            ));
        }
        if !self.has(member_id)? {
            return Ok(false);
        }
        let was = self.pins.remove(member_id)?;
        old_pins::hand_back(&self.dir);
        Ok(was)
    }

    /// Whether `name` has a PIN.
    pub fn has(&self, name: &str) -> io::Result<bool> {
        Ok(self.pins.names()?.iter().any(|n| n == name))
    }

    /// Every member with a PIN (not the engineer), in id order.
    pub fn member_ids(&self) -> io::Result<Vec<String>> {
        let mut names = self.pins.names()?;
        names.retain(|n| n != ENGINEER_ID);
        Ok(names)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The pepper of the tests that make a store by themselves.
    pub(crate) const PEPPER_1: [u8; PEPPER] = [1; PEPPER];

    impl PinStore {
        /// Whether `pin` is the one of `name`.
        pub(crate) fn is_of(&self, name: &str, pin: &str) -> bool {
            self.pins.is_of(name, pin).unwrap()
        }
    }

    fn store(dir: &Path) -> PinStore {
        PinStore::load(dir, PEPPER_1).unwrap()
    }

    fn is_of(dir: &Path, name: &str, pin: &str) -> bool {
        Pins::new(dir, Some(PEPPER_1)).is_of(name, pin).unwrap()
    }

    #[test]
    fn an_empty_directory_has_no_pins() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        assert!(!store.has(ENGINEER_ID).unwrap());
        assert_eq!(store.member_ids().unwrap(), Vec::<String>::new());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn pins_survive_a_reload_and_are_never_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        store(dir.path()).set(ENGINEER_ID, "2468").unwrap();
        store(dir.path()).set("member2", "8642").unwrap();
        store(dir.path()).set("member1", "1357").unwrap();
        let again = store(dir.path());
        assert!(again.has(ENGINEER_ID).unwrap());
        assert_eq!(again.member_ids().unwrap(), ["member1", "member2"]);
        assert!(is_of(dir.path(), ENGINEER_ID, "2468"));
        assert!(is_of(dir.path(), "member1", "1357"));
        assert!(!is_of(dir.path(), "member1", "2468"));
        let text = std::fs::read_to_string(dir.path().join(PINS_FILE)).unwrap();
        assert!(!text.contains("\"2468\"") && !text.contains("\"1357\""));
    }

    #[test]
    fn a_pin_is_exactly_four_ascii_digits_of_a_valid_name() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        for bad in ["", "123", "12345", "12a4", " 123", "１２３４"] {
            assert!(matches!(store.set("member1", bad), Err(PinError::Digits)));
        }
        assert!(store.set("../x", "2468").is_err());
        assert!(!dir.path().join(PINS_FILE).exists(), "nothing written");
        for ok in ["0000", "2468", "9999"] {
            store.set("member1", ok).unwrap();
        }
    }

    /// #58: a removed member's PIN is deleted and stays deleted; a member
    /// without one writes nothing; the engineer and a bad id are refused.
    #[test]
    fn remove_member_deletes_the_pin() {
        let dir = tempfile::tempdir().unwrap();
        let one = store(dir.path());
        one.set("member1", "1357").unwrap();
        one.set("member2", "2468").unwrap();
        assert!(one.remove_member("member1").unwrap());
        assert_eq!(store(dir.path()).member_ids().unwrap(), ["member2"]);
        for file in [PINS_FILE, old_pins::PIN_HASHES_FILE] {
            let text = std::fs::read_to_string(dir.path().join(file)).unwrap();
            assert!(!text.contains("member1"), "{file}: {text}");
        }
        let before = std::fs::read(dir.path().join(PINS_FILE)).unwrap();
        assert!(!one.remove_member("member3").unwrap());
        assert_eq!(std::fs::read(dir.path().join(PINS_FILE)).unwrap(), before);
        for bad in [ENGINEER_ID, "../x"] {
            let err = one.remove_member(bad).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad}");
        }
    }

    /// Never plaintext, never guessed empty: only a missing file means "no
    /// PINs yet".
    #[test]
    fn what_holds_no_hashes_is_a_load_error() {
        for text in [r#"{"member1":"1357"}"#, "{not json", ""] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(PINS_FILE), text).unwrap();
            let err = PinStore::load(dir.path(), PEPPER_1).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{text}");
            assert!(!err.to_string().contains("1357"), "{err}");
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(PINS_FILE)).unwrap();
        assert!(PinStore::load(dir.path(), PEPPER_1).is_err());
    }

    /// The PIN is changed even when the older servers' files cannot be
    /// written now; the next change brings both there.
    #[test]
    fn a_change_the_old_files_missed_reaches_them_with_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        store.set("member1", "1357").unwrap();
        let blocked = dir.path().join("token_floor.new");
        std::fs::create_dir(&blocked).unwrap();
        let old = dir.path().join(old_pins::PIN_HASHES_FILE);
        let before = std::fs::read_to_string(&old).unwrap();
        store.set("member1", "2468").unwrap();
        assert!(is_of(dir.path(), "member1", "2468"));
        assert_eq!(std::fs::read_to_string(&old).unwrap(), before);
        std::fs::remove_dir(&blocked).unwrap();
        store.set("member2", "8642").unwrap();
        let after = std::fs::read_to_string(&old).unwrap();
        assert!(after.contains("member2") && after != before);
        assert!(is_of(dir.path(), "member1", "2468"));
    }

    /// Changes go one way while the server runs: what the older servers'
    /// files say is news only at a start, also when a write there was cut
    /// short between two changes of one PIN.
    #[test]
    fn two_changes_in_a_row_end_at_the_second() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        store.set("member1", "1111").unwrap();
        let blocked = dir.path().join("pin_hashes_carried.new");
        std::fs::create_dir(&blocked).unwrap();
        store.set("member1", "2222").unwrap();
        store.set("member1", "3333").unwrap();
        assert!(is_of(dir.path(), "member1", "3333"));
    }
}
