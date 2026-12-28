//! Whose PIN is whose: `wstack_login::Pins` in `<config dir>/secrets/`
//! (`pins.json`, a name → argon2id hash), where the engineer is one name
//! among the others ([`ENGINEER_ID`]). The file of a server before 3.5.0
//! ([`OLDER_FILE`]) is never read; alone it is an error (#189).

use std::io;
use std::path::Path;

use wstack_login::{PEPPER, PinError, Pins};

/// The PINs' file inside the secrets directory.
pub const PINS_FILE: &str = "pins.json";
/// The PINs' file of a server before 3.5.0. 3.5.0 to 3.7.1 take it over.
pub const OLDER_FILE: &str = "pin_hashes.json";
/// Member id of the engineer; its PIN is the engineer PIN.
pub const ENGINEER_ID: &str = "engineer";
/// PIN length: the login's keypad sends at the fourth digit.
pub const PIN_LEN: usize = 4;

/// Whether `pin` is exactly [`PIN_LEN`] ASCII digits.
pub fn is_valid_pin_format(pin: &str) -> bool {
    pin.len() == PIN_LEN && pin.bytes().all(|b| b.is_ascii_digit())
}

/// An error when `dir` holds the PINs of a server before 3.5.0 alone, as a
/// backup of one does: read as a folder without PINs it would cost everybody
/// theirs. Beside [`PINS_FILE`] the older file means nothing.
fn no_older_folder(dir: &Path) -> io::Result<()> {
    let older = dir.join(OLDER_FILE);
    if dir.join(PINS_FILE).try_exists()? || !older.try_exists()? {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "{} is there without {PINS_FILE}: this folder is of a server before 3.5.0. Start \
             version 3.5.0 once, which takes its PINs over (or move the file away to give every \
             PIN again)",
            older.display()
        ),
    ))
}

/// Whether anybody has a PIN in `dir`: a new pepper would void each of them.
///
/// # Errors
///
/// As [`PinStore::load`].
pub fn any_pin(dir: &Path) -> io::Result<bool> {
    no_older_folder(dir)?;
    Ok(!Pins::new(dir, None).names()?.is_empty())
}

/// The PINs, to set and to remove them. The login looks at them by itself
/// (`wstack_login::Login`), so a change counts at once and ends the logins
/// made with the PIN before.
#[derive(Debug)]
pub struct PinStore {
    pins: Pins,
}

impl PinStore {
    /// Those of `secrets_dir`. A file that cannot be read, or that holds
    /// anything but argon2id hashes, is an error, and so is a folder of a
    /// server before 3.5.0.
    pub fn load(secrets_dir: &Path, pepper: [u8; PEPPER]) -> io::Result<Self> {
        no_older_folder(secrets_dir)?;
        let pins = Pins::new(secrets_dir, Some(pepper));
        pins.names()?;
        Ok(Self { pins })
    }

    /// Makes `pin` the one of `name` (a member's id or [`ENGINEER_ID`]).
    pub fn set(&self, name: &str, pin: &str) -> Result<(), PinError> {
        iem_core::config::validate_member_id(name)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        if !is_valid_pin_format(pin) {
            return Err(PinError::Digits);
        }
        self.pins.set(name, pin)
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
        self.pins.remove(member_id)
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = std::fs::metadata(dir.path().join(PINS_FILE)).unwrap();
            assert_eq!(file.permissions().mode() & 0o777, 0o600);
        }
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
        let text = std::fs::read_to_string(dir.path().join(PINS_FILE)).unwrap();
        assert!(!text.contains("member1"), "{text}");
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
        for text in [
            r#"{"member1":"1357"}"#,
            r#"{"member1":1357}"#,
            "{not json",
            "",
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(PINS_FILE), text).unwrap();
            for err in [
                PinStore::load(dir.path(), PEPPER_1).unwrap_err(),
                any_pin(dir.path()).unwrap_err(),
            ] {
                assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{text}");
                assert!(!err.to_string().contains("1357"), "{err}");
            }
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(PINS_FILE)).unwrap();
        assert!(PinStore::load(dir.path(), PEPPER_1).is_err());
        assert!(any_pin(dir.path()).is_err());
    }

    /// #189: a folder of a server before 3.5.0 (an old backup) is never read
    /// as one where nobody has a PIN, whatever its file holds; nothing in it
    /// changes and nothing of it is shown.
    #[test]
    fn a_folder_of_an_older_server_is_an_error() {
        for text in [r#"{"engineer":"1357"}"#, r#"{"members":{}}"#, "{}", ""] {
            let dir = tempfile::tempdir().unwrap();
            let older = dir.path().join(OLDER_FILE);
            std::fs::write(&older, text).unwrap();
            for err in [
                PinStore::load(dir.path(), PEPPER_1).unwrap_err(),
                any_pin(dir.path()).unwrap_err(),
            ] {
                assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{text}");
                let said = err.to_string();
                assert!(said.contains("Start version 3.5.0 once"), "{said}");
                assert!(!said.contains("1357"), "{said}");
            }
            assert_eq!(std::fs::read_to_string(&older).unwrap(), text);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    /// #189: beside `pins.json` the older servers' files are neither read
    /// nor written, until somebody deletes them.
    #[test]
    fn older_files_beside_the_pins_mean_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let first = store(dir.path());
        first.set("member1", "1357").unwrap();
        let older = [OLDER_FILE, "pin_hashes_carried.json", "token_floor.json"];
        for file in older {
            std::fs::write(dir.path().join(file), "{not json").unwrap();
        }
        assert!(any_pin(dir.path()).unwrap());
        let store = store(dir.path());
        assert!(store.is_of("member1", "1357"));
        store.set("member2", "2468").unwrap();
        assert!(store.remove_member("member1").unwrap());
        assert_eq!(store.member_ids().unwrap(), ["member2"]);
        for file in older {
            let text = std::fs::read_to_string(dir.path().join(file)).unwrap();
            assert_eq!(text, "{not json", "{file}");
        }
    }

    /// Two programs at once: neither loses the other's PIN.
    #[test]
    fn changes_at_the_same_time_all_count() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::thread::scope(|s| {
            for i in 1..=4 {
                s.spawn(move || store(d).set(&format!("member{i}"), "1357").unwrap());
            }
        });
        assert_eq!(store(d).member_ids().unwrap().len(), 4);
    }

    #[test]
    fn a_folder_that_is_not_there_is_not_made() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = dir.path().join("secrets");
        assert!(store(&secrets).member_ids().unwrap().is_empty());
        assert!(!any_pin(&secrets).unwrap());
        assert!(!secrets.exists());
    }
}
