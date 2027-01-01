//! A file's NAME reaching the disk (#155: the box loses power without a
//! shutdown). Syncing a file makes its bytes durable, not its directory
//! entry: after a create, a rename or a removal the parent directory must be
//! synced too, or a power cut can bring back the old name (an old
//! `active.json`, a removed `switch.json`) or lose the new one.

use std::io;
use std::path::Path;

use wstack_keep::For;

/// Syncs the directory that holds `path`, so a create, rename or removal of
/// `path` survives a power cut. A bare file name (no parent) is the working
/// directory's entry: synced as `.`.
pub fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let dir = match path.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        std::fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(test)]
    record::push(path);
    Ok(())
}

/// Replaces the file at `path` whole: a crash or a power cut leaves the old
/// one or the new one, never an empty or a partial one, and after the return
/// it is the new one (#206, `wstack-keep`).
pub fn replace(path: &Path, data: &[u8]) -> io::Result<()> {
    wstack_keep::replace(path, data, For::Everybody)?;
    #[cfg(test)]
    record::push(path);
    Ok(())
}

/// Makes the secret at `path`, which only its owner can read: whole or not at
/// all, never over one that is there (`AlreadyExists`), and after the return
/// it is on the disk (#155, `wstack-keep`).
pub fn create(path: &Path, data: &[u8]) -> io::Result<()> {
    wstack_keep::create(path, data, For::Owner)?;
    #[cfg(test)]
    record::push(path);
    Ok(())
}

/// The names this thread made durable, for tests: a missing directory sync
/// cannot be seen any other way short of cutting the power.
#[cfg(test)]
pub(crate) mod record {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    thread_local! {
        static SYNCED: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn push(path: &Path) {
        SYNCED.with(|s| s.borrow_mut().push(path.to_path_buf()));
    }

    /// Takes the names made durable on this thread since the last take.
    pub(crate) fn take() -> Vec<PathBuf> {
        SYNCED.with(|s| std::mem::take(&mut *s.borrow_mut()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_parent_records_the_name_it_made_durable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.json");
        std::fs::write(&path, b"{}").unwrap();
        record::take();
        sync_parent(&path).unwrap();
        assert_eq!(record::take(), vec![path]);
    }

    #[test]
    fn a_secret_is_never_made_over_another_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x");
        record::take();
        create(&path, b"first").unwrap();
        let second = create(&path, b"second").unwrap_err();
        assert_eq!(second.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(record::take(), [path]);
    }

    #[test]
    fn a_missing_directory_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gone").join("x.json");
        assert!(sync_parent(&path).is_err());
        assert!(record::take().is_empty());
    }
}
