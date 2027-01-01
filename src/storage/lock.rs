//! Process-wide and cross-process exclusive store locks.
//!
//! A persistent sibling lock file is locked with the safe, cross-platform `fs4`
//! API. The OS releases the advisory lock when the process exits. Lock files
//! are deliberately not removed: unlinking a locked file can split lock
//! identity between processes. Identity is canonicalized as far as possible.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fs4::FileExt;

/// Shared lock registry that outlives individual guards.
pub type SharedPathLock = Arc<PathLock>;

/// Errors from acquiring the path lock.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    /// The file is already open in this process or another process.
    #[error("{0} is already open")]
    AlreadyOpen(String),
    /// The lock state could not be recorded.
    #[error("lock registry is poisoned")]
    Poisoned,
    /// The lock file could not be opened or locked.
    #[error("could not lock {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// Registry of store files currently open in this process.
#[derive(Debug, Default)]
pub struct PathLock {
    open: std::sync::Mutex<HashSet<PathBuf>>,
}

impl PathLock {
    /// Create an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Lock `path` exclusively in this process and across cooperating processes.
    pub fn lock(self: &Arc<Self>, path: &Path) -> Result<LockGuard, LockError> {
        let identity = identity(path);
        let mut open = self.open.lock().map_err(|_| LockError::Poisoned)?;
        if open.contains(&identity) {
            return Err(LockError::AlreadyOpen(path.display().to_string()));
        }
        let lock_path = lock_path(&identity);
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent).map_err(|source| LockError::Io {
                path: parent.display().to_string(),
                source,
            })?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|source| LockError::Io {
                path: lock_path.display().to_string(),
                source,
            })?;
        match FileExt::try_lock(&file) {
            Ok(()) => (),
            Err(_) => return Err(LockError::AlreadyOpen(path.display().to_string())),
        }
        open.insert(identity.clone());
        Ok(LockGuard {
            registry: Arc::clone(self),
            identity,
            _file: file,
        })
    }
}

/// The lock held while a store file is open. Unlocks on drop.
#[derive(Debug)]
pub struct LockGuard {
    registry: Arc<PathLock>,
    identity: PathBuf,
    // Keep the descriptor alive: OS lock lifetime is bound to it.
    _file: File,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if let Ok(mut open) = self.registry.open.lock() {
            open.remove(&self.identity);
        }
    }
}

fn lock_path(identity: &Path) -> PathBuf {
    let mut name = identity.as_os_str().to_owned();
    name.push(".pdpw.lock");
    PathBuf::from(name)
}

/// Canonicalize the nearest existing ancestor too, so a lock taken before
/// creation has the same identity as one taken after creation.
fn identity(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
    };
    let mut ancestor = absolute.as_path();
    let mut suffix = Vec::new();
    loop {
        if let Ok(mut canonical) = fs::canonicalize(ancestor) {
            for component in suffix.iter().rev() {
                canonical.push(component);
            }
            return canonical;
        }
        let Some(name) = ancestor.file_name() else {
            return absolute;
        };
        suffix.push(name.to_os_string());
        let Some(parent) = ancestor.parent() else {
            return absolute;
        };
        ancestor = parent;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("pdpw-lock-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("a.pdpw");
        fs::write(&path, b"x").expect("write file");
        (dir, path)
    }

    #[test]
    fn same_file_cannot_be_locked_twice_and_unlocks() {
        let (dir, path) = temp_file("twice");
        let lock = Arc::new(PathLock::new());
        let guard = lock.lock(&path).expect("first lock");
        assert!(matches!(lock.lock(&path), Err(LockError::AlreadyOpen(_))));
        drop(guard);
        assert!(lock.lock(&path).is_ok());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn different_paths_to_same_file_share_identity() {
        let (dir, path) = temp_file("id");
        let via_dot = dir.join(".").join("a.pdpw");
        let lock = Arc::new(PathLock::new());
        let _guard = lock.lock(&path).unwrap();
        assert!(matches!(
            lock.lock(&via_dot),
            Err(LockError::AlreadyOpen(_))
        ));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn distinct_files_lock_independently() {
        let (dir, path) = temp_file("distinct");
        let other = dir.join("b.pdpw");
        fs::write(&other, b"y").unwrap();
        let lock = Arc::new(PathLock::new());
        let _a = lock.lock(&path).unwrap();
        assert!(lock.lock(&other).is_ok());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn nonexistent_destination_identity_is_stable_after_creation() {
        let root = std::env::temp_dir().join(format!("pdpw-lock-create-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("nested").join("store.pdpw");
        let lock = Arc::new(PathLock::new());
        let guard = lock.lock(&path).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"x").unwrap();
        assert!(matches!(lock.lock(&path), Err(LockError::AlreadyOpen(_))));
        drop(guard);
        let _ = fs::remove_dir_all(root);
    }
}
