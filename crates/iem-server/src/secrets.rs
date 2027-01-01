//! Runtime secrets generated on the box — never in git or the site config
//! (program spec §5.3): the JWT signing key and the VAPID private key, one
//! owner-only file each in `<config dir>/secrets/`. A file is created once and
//! never overwritten; an empty or unreadable file is an error, not a reason to
//! generate a new secret.

use std::io::{self, Write};
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand_core::{OsRng, RngCore};
use wstack_push::{Key, KeyError};

/// Sub-directory of the config directory holding every runtime secret.
pub const SECRETS_DIR: &str = "secrets";
/// JWT signing key (base64url of 32 random bytes).
pub const JWT_SECRET_FILE: &str = "jwt_secret";
/// VAPID private key (base64url P-256 scalar).
pub const VAPID_PRIVATE_FILE: &str = "vapid_private";

/// Secrets the server needs at start-up.
#[derive(Clone)]
pub struct Secrets {
    pub jwt_secret: String,
    /// The key the phones' push services know this server by (VAPID).
    /// None when its file holds none: then there are no notices, and the mixer
    /// runs.
    pub push_key: Option<Key>,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Secrets").finish_non_exhaustive()
    }
}

/// Load the secrets from `dir`, creating each missing one.
pub fn load_or_create(dir: &Path) -> io::Result<Secrets> {
    std::fs::create_dir_all(dir)?;
    let jwt_secret = read_or_create(&dir.join(JWT_SECRET_FILE), new_jwt_secret)?;
    let push_key = open_push_key(&dir.join(VAPID_PRIVATE_FILE))
        .inspect_err(|e| tracing::error!("no notices to the phones: {e}"))
        .ok();
    Ok(Secrets {
        jwt_secret,
        push_key,
    })
}

/// The key in `path`, made when there is none; the name of a new one reaches
/// the disk (#155), because a lost key silences every phone.
fn open_push_key(path: &Path) -> io::Result<Key> {
    let new = !path.try_exists()?;
    let key = Key::open(path).map_err(|e| key_error(path, e))?;
    if new {
        crate::durable::sync_parent(path)?;
        tracing::info!(path = %path.display(), "generated a new runtime secret");
    }
    Ok(key)
}

fn key_error(path: &Path, e: KeyError) -> io::Error {
    let kind = match &e {
        KeyError::File(e) => e.kind(),
        KeyError::NotAKey | KeyError::NoChance => io::ErrorKind::InvalidData,
    };
    io::Error::new(kind, format!("the vapid key {}: {e}", path.display()))
}

/// The VAPID private key from `dir`, read only: a missing key is an error,
/// never made here. Only the server's start creates the secrets; a notice
/// must leave the directory as it is.
pub fn load_vapid(dir: &Path) -> io::Result<Key> {
    let path = dir.join(VAPID_PRIVATE_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => Key::read(&text).map_err(|e| key_error(&path, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "no vapid key yet ({}): the server has not run and no band import has",
                path.display()
            ),
        )),
        Err(e) => Err(e),
    }
}

fn new_jwt_secret() -> String {
    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    URL_SAFE_NO_PAD.encode(key)
}

fn read_or_create(path: &Path, generate: fn() -> String) -> io::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let value = text.trim().to_string();
            if value.is_empty() {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} is empty", path.display()),
                ))
            } else {
                Ok(value)
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let value = generate();
            create_private(path, value.as_bytes())?;
            tracing::info!(path = %path.display(), "generated a new runtime secret");
            Ok(value)
        }
        Err(e) => Err(e),
    }
}

/// Create `path` exclusively (never overwrite) and write `data`; owner-only on Unix.
pub(crate) fn write_new_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(data)?;
    file.sync_all()
}

/// Create `path` with `data`, never overwriting: the bytes go to a synced
/// owner-only temporary file first, which then takes the name by a hard
/// link (fails when `path` exists), and the directory is synced (#155). So
/// the name never shows an empty or partial secret, even after a power cut
/// during the first start, which would otherwise refuse every later start.
/// A temporary file a cut creation left is removed first.
pub(crate) fn create_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("new");
    let _ = std::fs::remove_file(&tmp);
    write_new_private(&tmp, data)?;
    let linked = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    linked?;
    crate::durable::sync_parent(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn public_of(secrets: &Secrets) -> String {
        secrets.push_key.as_ref().unwrap().public()
    }

    /// #155: a new secret's name reaches the disk, and only with its synced
    /// bytes: a power cut during the first start must not leave an empty
    /// secret, which refuses every later start.
    #[test]
    fn a_new_secret_appears_whole_and_its_name_is_made_durable() {
        let dir = tempfile::tempdir().unwrap();
        // A temporary file a cut first start left behind.
        std::fs::write(dir.path().join("jwt_secret.new"), b"").unwrap();
        crate::durable::record::take();
        let s = load_or_create(dir.path()).unwrap();
        let synced = crate::durable::record::take();
        for name in [JWT_SECRET_FILE, VAPID_PRIVATE_FILE] {
            assert!(
                synced.contains(&dir.path().join(name)),
                "{name}: {synced:?}"
            );
        }
        let files = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(files, 2, "no temporary file is left");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(JWT_SECRET_FILE)).unwrap(),
            s.jwt_secret
        );
    }

    #[test]
    fn creates_both_secrets_once_and_reloads_them() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create(dir.path()).unwrap();
        let second = load_or_create(dir.path()).unwrap();
        assert_eq!(first.jwt_secret, second.jwt_secret);
        assert_eq!(public_of(&first), public_of(&second));
        assert_eq!(URL_SAFE_NO_PAD.decode(&first.jwt_secret).unwrap().len(), 32);
    }

    #[test]
    fn two_installations_get_different_secrets() {
        let a = load_or_create(tempfile::tempdir().unwrap().path()).unwrap();
        let b = load_or_create(tempfile::tempdir().unwrap().path()).unwrap();
        assert_ne!(a.jwt_secret, b.jwt_secret);
        assert_ne!(public_of(&a), public_of(&b));
    }

    #[test]
    fn an_empty_secret_file_is_an_error_not_a_new_secret() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(JWT_SECRET_FILE), "").unwrap();
        assert_eq!(
            load_or_create(dir.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join(JWT_SECRET_FILE)).unwrap(),
            ""
        );
    }

    #[test]
    fn an_existing_secret_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(JWT_SECRET_FILE), "kept-value\n").unwrap();
        assert_eq!(load_or_create(dir.path()).unwrap().jwt_secret, "kept-value");
    }

    #[test]
    fn write_new_private_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x");
        write_new_private(&path, b"first").unwrap();
        assert!(write_new_private(&path, b"second").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
    }

    #[cfg(unix)]
    #[test]
    fn secret_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        load_or_create(dir.path()).unwrap();
        for name in [JWT_SECRET_FILE, VAPID_PRIVATE_FILE] {
            let mode = std::fs::metadata(dir.path().join(name))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }

    #[test]
    fn debug_output_never_shows_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = load_or_create(dir.path()).unwrap();
        let key = std::fs::read_to_string(dir.path().join(VAPID_PRIVATE_FILE)).unwrap();
        let shown = format!("{secrets:?}");
        assert!(!shown.contains(&secrets.jwt_secret));
        assert!(!shown.contains(&key));
        assert_eq!(shown, "Secrets { .. }");
    }

    #[test]
    fn an_unreadable_secret_file_is_an_error_not_a_new_secret() {
        // The path exists but is not a readable file: the read error comes
        // back; only a missing file is generated (a create attempt would fail
        // with AlreadyExists instead).
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(JWT_SECRET_FILE);
        std::fs::create_dir(&path).unwrap();
        let err = load_or_create(dir.path()).unwrap_err();
        assert_ne!(err.kind(), io::ErrorKind::AlreadyExists, "{err}");
        assert!(path.is_dir());
    }

    /// The key the phones know stays the same with the part that reads it
    /// now (#207). Known answer for the synthetic scalar 0x07…07, computed
    /// with OpenSSL (Python's `cryptography`).
    #[test]
    fn a_key_that_is_there_keeps_its_public_half() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(VAPID_PRIVATE_FILE);
        let text = format!(" {}\n", URL_SAFE_NO_PAD.encode([7u8; 32]));
        std::fs::write(&file, &text).unwrap();
        let public = "BB4YUy_UdUwC8wQdnHXOszuD_9gax85P6ILMscmLxYlupGwxHE4v9A3ZajZT5uRURdMt_khuztdcepDGoYiBwKM";
        assert_eq!(load_vapid(dir.path()).unwrap().public(), public);
        assert_eq!(public_of(&load_or_create(dir.path()).unwrap()), public);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }

    #[test]
    fn a_file_that_holds_no_key_costs_the_notices_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(VAPID_PRIVATE_FILE);
        for text in ["   \n\t ", "no key"] {
            std::fs::write(&file, text).unwrap();
            let err = load_vapid(dir.path()).err().unwrap();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert!(err.to_string().contains(VAPID_PRIVATE_FILE), "{err}");
            assert!(load_or_create(dir.path()).unwrap().push_key.is_none());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
    }

    #[test]
    fn load_vapid_reports_a_missing_key_as_not_found_with_guidance() {
        let dir = tempfile::tempdir().unwrap();
        let err = load_vapid(dir.path()).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(err.to_string().contains("no vapid key yet"), "{err}");
    }

    #[test]
    fn load_vapid_passes_through_a_non_not_found_read_error() {
        // The key path is a directory: `read_to_string` fails with an error
        // whose kind is NOT NotFound, and load_vapid must pass it through
        // rather than report "no vapid key yet".
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(VAPID_PRIVATE_FILE)).unwrap();
        let err = load_vapid(dir.path()).err().unwrap();
        assert_ne!(err.kind(), io::ErrorKind::NotFound, "{err}");
        assert!(!err.to_string().contains("no vapid key yet"), "{err}");
    }
}
