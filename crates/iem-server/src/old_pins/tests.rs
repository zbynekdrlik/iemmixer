//! The server's files between this server and an older one. An older
//! server's part (its login checks `pin_hashes.json` with the same pepper
//! and takes a token issued at or after the floor) is played by writing the
//! files as it does.

use super::*;
use crate::pin_store::PinStore;
use crate::pin_store::tests::PEPPER_1;
use wstack_login::Pins;

/// A hash of `pin` as every server makes it.
fn hash(pin: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    Pins::new(dir.path(), Some(PEPPER_1)).set("x", pin).unwrap();
    let all: Hashes = read(dir.path(), PINS_FILE).unwrap().unwrap();
    all["x"].clone()
}

/// What an older server writes.
fn older(dir: &Path, engineer: Option<&str>, members: &[(&str, &str)]) {
    let members: Hashes = members
        .iter()
        .map(|(n, h)| (n.to_string(), h.to_string()))
        .collect();
    let old = serde_json::json!({"engineer": engineer, "members": members});
    std::fs::write(dir.join(PIN_HASHES_FILE), old.to_string()).unwrap();
}

fn pins(dir: &Path) -> Hashes {
    read(dir, PINS_FILE).unwrap().unwrap_or_default()
}

fn old(dir: &Path) -> Hashes {
    read_old(dir).unwrap().unwrap_or_default().hashes()
}

fn floors(dir: &Path) -> BTreeMap<String, u64> {
    read(dir, TOKEN_FLOOR_FILE).unwrap().unwrap_or_default()
}

fn start(dir: &Path) -> PinStore {
    PinStore::load(dir, PEPPER_1).unwrap()
}

fn is_of(dir: &Path, name: &str, pin: &str) -> bool {
    Pins::new(dir, Some(PEPPER_1)).is_of(name, pin).unwrap()
}

/// The first start after the update: every PIN stays the one it was, and no
/// token of the older server is ended (nobody changed a PIN).
#[test]
fn every_pin_is_carried_over_once_and_stays_valid() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (e, m) = (hash("2468"), hash("1357"));
    older(d, Some(&e), &[("member1", &m)]);
    let store = start(d);
    assert!(is_of(d, "engineer", "2468") && is_of(d, "member1", "1357"));
    assert_eq!(store.member_ids().unwrap(), ["member1"]);
    assert_eq!(floors(d), BTreeMap::new());
    assert_eq!(old(d), pins(d));
    let before = std::fs::metadata(d.join(PINS_FILE)).unwrap();
    start(d);
    let after = std::fs::metadata(d.join(PINS_FILE)).unwrap();
    assert_eq!(before.modified().unwrap(), after.modified().unwrap());
    #[cfg(unix)]
    for file in [PINS_FILE, CARRIED_FILE] {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(d.join(file)).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o600, "{file}");
    }
}

/// `deploy.sh --back` after a change: the older server knows the new PIN
/// only, and takes no token issued before the change.
#[test]
fn a_changed_pin_and_its_floor_reach_the_older_server() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    older(d, Some(&hash("2468")), &[("member1", &hash("1357"))]);
    let store = start(d);
    let (then, engineer) = (iem_core::unix_now() as u64, old(d)["engineer"].clone());
    store.set("member1", "8642").unwrap();
    assert_eq!(old(d), pins(d));
    assert_eq!(old(d)["engineer"], engineer, "nobody else's");
    assert!(is_of(d, "member1", "8642") && !is_of(d, "member1", "1357"));
    let floors_now = floors(d);
    assert!(floors_now["member1"] >= then);
    assert_eq!(floors_now.len(), 1, "nobody else's tokens end");
}

#[test]
fn a_removed_person_is_gone_for_the_older_server_too() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    older(d, None, &[("member1", &hash("1357"))]);
    let store = start(d);
    assert!(store.remove_member("member1").unwrap());
    assert_eq!(old(d), Hashes::new());
    assert!(floors(d).contains_key("member1"));
    assert!(start(d).member_ids().unwrap().is_empty(), "and stays gone");
}

/// Back, a PIN changed, one given and one removed there, and forward again:
/// each of them counts here, and what was changed here before still does.
#[test]
fn what_the_older_server_changed_meanwhile_is_taken_over() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (m1, m2, m3) = (hash("1111"), hash("2222"), hash("3333"));
    older(
        d,
        None,
        &[("member1", &m1), ("member2", &m2), ("member3", &m3)],
    );
    start(d).set("member3", "4444").unwrap();
    let mine = old(d)["member3"].clone();
    let floor = floors(d)["member3"];
    older(
        d,
        Some(&hash("9999")),
        &[("member1", &hash("5555")), ("member3", &mine)],
    );
    let store = start(d);
    assert_eq!(store.member_ids().unwrap(), ["member1", "member3"]);
    assert!(is_of(d, "engineer", "9999"));
    assert!(is_of(d, "member1", "5555") && !is_of(d, "member1", "1111"));
    assert!(is_of(d, "member3", "4444"));
    assert_eq!(floors(d)["member3"], floor);
    assert_eq!(old(d), pins(d));
}

/// A power cut between any two of the steps of a change: the next start ends
/// where the change would have.
#[test]
fn a_cut_anywhere_is_healed_by_the_next_start() {
    let (m1, new) = (hash("1111"), hash("2222"));
    let map = |h: &str| Hashes::from([("member1".to_string(), h.to_string())]);
    // (pins.json, the old file, carried) after each step of a change here.
    for (pins_now, old_now, carried) in [
        (&new, &m1, &m1),
        (&new, &new, &m1),
        (&new, &new, &new),
        // And of a change that an older server made.
        (&m1, &new, &m1),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        write(d, PINS_FILE, &map(pins_now)).unwrap();
        older(d, None, &[("member1", old_now)]);
        write(d, CARRIED_FILE, &map(carried)).unwrap();
        start(d);
        assert_eq!(pins(d), map(&new));
        assert_eq!(old(d), map(&new));
        assert_eq!(read::<Hashes>(d, CARRIED_FILE).unwrap(), Some(map(&new)));
        let raised = floors(d).contains_key("member1");
        assert_eq!(raised, old_now == &m1, "raised before the old file");
    }
}

/// A backup of an older server put on this box: `band_receive.py` moves away
/// what it does not hold, `pins.json` and the carried hashes.
#[test]
fn an_older_backup_counts_whole() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let m1 = hash("1111");
    older(d, None, &[("member1", &m1)]);
    start(d);
    std::fs::remove_file(d.join(PINS_FILE)).unwrap();
    // Also with the carried hashes left behind.
    start(d);
    assert!(is_of(d, "member1", "1111"));
    // No information in a file that is not there: nobody loses their PIN.
    std::fs::remove_file(d.join(PIN_HASHES_FILE)).unwrap();
    start(d);
    assert!(is_of(d, "member1", "1111"));
    assert_eq!(old(d), pins(d), "and it is there again");
}

/// Two programs at once: neither loses the other's PIN.
#[test]
fn changes_at_the_same_time_all_count() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::thread::scope(|s| {
        for i in 1..=4 {
            s.spawn(move || start(d).set(&format!("member{i}"), "1357").unwrap());
        }
    });
    assert_eq!(pins(d).len(), 4);
    assert_eq!(old(d), pins(d));
}

/// #58: the hashes a much older server archived are no login and are
/// deleted; `imported` of a still older one is read over.
#[test]
fn archived_hashes_are_no_login_and_go() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let text = format!(
        r#"{{"members":{{"member1":"{}"}},"archived":{{"member2":"{}"}},"imported":["member1"]}}"#,
        hash("1357"),
        hash("2468")
    );
    std::fs::write(d.join(PIN_HASHES_FILE), text).unwrap();
    assert_eq!(start(d).member_ids().unwrap(), ["member1"]);
    let text = std::fs::read_to_string(d.join(PIN_HASHES_FILE)).unwrap();
    assert!(!text.contains("archived") && !text.contains("member2"));
    let only = format!(r#"{{"archived":{{"member2":"{}"}}}}"#, hash("2468"));
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join(PIN_HASHES_FILE), only).unwrap();
    assert!(
        !any_pin(other.path()).unwrap(),
        "a new pepper voids nothing"
    );
}

/// Never plaintext and never guessed empty, in none of the old file's parts;
/// the error shows no value, and nothing is written.
#[test]
fn an_old_file_that_holds_no_hashes_is_an_error() {
    for text in [
        r#"{"engineer":"1357"}"#,
        r#"{"members":{"member1":"1357"}}"#,
        r#"{"archived":{"member1":"1357"}}"#,
        "{\"members\":{\"member1\": 1357}}",
        "",
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PIN_HASHES_FILE), text).unwrap();
        for err in [
            PinStore::load(dir.path(), PEPPER_1).unwrap_err(),
            any_pin(dir.path()).unwrap_err(),
        ] {
            assert_eq!(err.kind(), ErrorKind::InvalidData, "{text}");
            assert!(!err.to_string().contains("1357"), "{err}");
        }
        assert!(!dir.path().join(PINS_FILE).exists(), "{text}");
    }
}

/// Only a file that is not there means nobody: one that cannot be read would
/// otherwise cost everybody their PIN.
#[test]
fn an_old_file_that_cannot_be_read_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(PIN_HASHES_FILE)).unwrap();
    assert!(PinStore::load(dir.path(), PEPPER_1).is_err());
    assert!(any_pin(dir.path()).is_err());
    assert!(!dir.path().join(PINS_FILE).exists());
}

/// The band is served although the way back cannot be written.
#[tracing_test::traced_test]
#[test]
fn files_of_the_way_back_that_cannot_be_written_stop_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::create_dir(d.join(TOKEN_FLOOR_FILE)).unwrap();
    let store = start(d);
    store.set("member1", "1357").unwrap();
    assert!(is_of(d, "member1", "1357"));
    assert!(
        !d.join(PIN_HASHES_FILE).exists(),
        "no PIN without its floor"
    );
    assert!(logs_contain("would not know the PINs as they are now"));
}

#[test]
fn a_folder_that_is_not_there_is_not_made() {
    let dir = tempfile::tempdir().unwrap();
    carry(&dir.path().join("secrets")).unwrap();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
