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
    pub vapid_private_key: String,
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
    let vapid_private_key = read_or_create(&dir.join(VAPID_PRIVATE_FILE), new_vapid_private_key)?;
    Ok(Secrets {
        jwt_secret,
        vapid_private_key,
    })
}

/// The VAPID private key from `dir`, read only: a missing key is an error,
/// never made here. Only the server's start creates the secrets; a notice
/// must leave the directory as it is.
pub fn load_vapid(dir: &Path) -> io::Result<String> {
    let path = dir.join(VAPID_PRIVATE_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) if !text.trim().is_empty() => Ok(text.trim().to_string()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is empty", path.display()),
        )),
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

fn new_vapid_private_key() -> String {
    use p256::elliptic_curve::Generate;
    URL_SAFE_NO_PAD.encode(p256::SecretKey::generate().to_bytes())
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

/// Replace `path` whole with `data`: a new owner-only (Unix) temporary file
/// next to it, then a rename, so a crash never leaves half a secret. For the
/// secrets that are meant to change (a rotated Cloudflare token, a renewed
/// certificate key; #91, ported from fohmixer 9f3d440 `secrets.rs`). A
/// temporary file a crashed write left is removed first; one that cannot be
/// removed fails the exclusive create below.
pub(crate) fn replace_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("new");
    let _ = std::fs::remove_file(&tmp);
    write_new_private(&tmp, data)?;
    std::fs::rename(&tmp, path)?;
    // The rename reaches the disk too, so a power cut never brings an old
    // value back. The new file already serves, so a failed sync only warns.
    if let Err(e) = crate::durable::sync_parent(path) {
        tracing::warn!(path = %path.display(), error = %e, "the file is saved, the folder's sync failed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_private_replaces_the_whole_file_and_leaves_no_temporary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token.test");
        replace_private(&path, b"first").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        // A stale temporary file of a crashed write does not block the next one.
        std::fs::write(dir.path().join("token.new"), b"stale").unwrap();
        replace_private(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert!(!dir.path().join("token.new").exists());
    }

    #[test]
    fn replace_private_reports_a_temporary_it_cannot_remove() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("token.new")).unwrap();
        assert!(replace_private(&dir.path().join("token.test"), b"x").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_secret_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token.test");
        std::fs::write(&path, b"old").unwrap();
        replace_private(&path, b"x").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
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
            assert!(!dir.path().join(name).with_extension("new").exists());
        }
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
        assert_eq!(first.vapid_private_key, second.vapid_private_key);
        assert_eq!(URL_SAFE_NO_PAD.decode(&first.jwt_secret).unwrap().len(), 32);
        assert!(iem_core::Config::vapid_public_key_base64url(&first.vapid_private_key).is_ok());
    }

    #[test]
    fn two_installations_get_different_secrets() {
        let a = load_or_create(tempfile::tempdir().unwrap().path()).unwrap();
        let b = load_or_create(tempfile::tempdir().unwrap().path()).unwrap();
        assert_ne!(a.jwt_secret, b.jwt_secret);
        assert_ne!(a.vapid_private_key, b.vapid_private_key);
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
        let secrets = load_or_create(tempfile::tempdir().unwrap().path()).unwrap();
        let shown = format!("{secrets:?}");
        assert!(!shown.contains(&secrets.jwt_secret));
        assert!(!shown.contains(&secrets.vapid_private_key));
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

    #[test]
    fn load_vapid_reads_and_trims_a_present_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(VAPID_PRIVATE_FILE), "  the-key\n").unwrap();
        assert_eq!(load_vapid(dir.path()).unwrap(), "the-key");
    }

    #[test]
    fn load_vapid_rejects_an_empty_or_whitespace_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(VAPID_PRIVATE_FILE), "   \n\t ").unwrap();
        let err = load_vapid(dir.path()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("is empty"), "{err}");
    }

    #[test]
    fn load_vapid_reports_a_missing_key_as_not_found_with_guidance() {
        let dir = tempfile::tempdir().unwrap();
        let err = load_vapid(dir.path()).unwrap_err();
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
        let err = load_vapid(dir.path()).unwrap_err();
        assert_ne!(err.kind(), io::ErrorKind::NotFound, "{err}");
        assert!(!err.to_string().contains("no vapid key yet"), "{err}");
    }
}
