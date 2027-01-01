//! In-process path lock: a `.pdpw` file is never opened twice at once.
//!
//! The registry tracks the canonical identity of every open store file, so
//! `./default.pdpw` and `default.pdpw` are the same file. A guard holds the
//! entry and removes it on drop. Cross-process locking is not available
//! without `unsafe`/libc in stable std; the rule is enforced per process.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Shared lock registry that outlives individual guards.
pub type SharedPathLock = Arc<PathLock>;

/// Errors from acquiring the path lock.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    /// The file is already open in this process.
    #[error("{0} is already open")]
    AlreadyOpen(String),
    /// The lock state could not be recorded.
    #[error("lock registry is poisoned")]
    Poisoned,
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

    /// Lock `path` for exclusive use, returning a guard that unlocks on drop.
    ///
    /// Fails with [`LockError::AlreadyOpen`] if the same file is already
    /// locked.
    pub fn lock(self: &Arc<Self>, path: &Path) -> Result<LockGuard, LockError> {
        let identity = identity(path);
        let mut open = self.open.lock().map_err(|_| LockError::Poisoned)?;
        if !open.insert(identity.clone()) {
            return Err(LockError::AlreadyOpen(path.display().to_string()));
        }
        Ok(LockGuard {
            registry: Arc::clone(self),
            identity,
        })
    }
}

/// The lock held while a store file is open. Unlocks on drop.
#[derive(Debug)]
pub struct LockGuard {
    registry: Arc<PathLock>,
    identity: PathBuf,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if let Ok(mut open) = self.registry.open.lock() {
            open.remove(&self.identity);
        }
    }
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
        if let Ok(mut canonical) = std::fs::canonicalize(ancestor) {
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
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("a.pdpw");
        std::fs::write(&path, b"x").expect("write file");
        (dir, path)
    }

    #[test]
    fn same_file_cannot_be_locked_twice() {
        let (dir, path) = temp_file("twice");
        let lock = Arc::new(PathLock::new());
        let guard = lock.lock(&path).expect("first lock succeeds");
        assert!(matches!(lock.lock(&path), Err(LockError::AlreadyOpen(_))));
        drop(guard);
        assert!(lock.lock(&path).is_ok(), "lock released on drop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn different_paths_to_same_file_are_one_identity() {
        let (dir, path) = temp_file("id");
        let via_dot = dir.join(".").join("a.pdpw");
        let lock = Arc::new(PathLock::new());
        let _guard = lock.lock(&path).expect("first lock");
        assert!(matches!(
            lock.lock(&via_dot),
            Err(LockError::AlreadyOpen(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn distinct_files_lock_independently() {
        let (dir, path) = temp_file("distinct");
        let other = dir.join("b.pdpw");
        std::fs::write(&other, b"y").expect("write file");
        let lock = Arc::new(PathLock::new());
        let _a = lock.lock(&path).expect("lock a");
        assert!(lock.lock(&other).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn missing_path_keeps_identity_after_creation() {
        let root = std::env::temp_dir().join(format!("pdpw-lock-create-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("nested").join("store.pdpw");
        let lock = Arc::new(PathLock::new());
        let _guard = lock.lock(&path).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"x").unwrap();
        assert!(matches!(lock.lock(&path), Err(LockError::AlreadyOpen(_))));
        let _ = std::fs::remove_dir_all(root);
    }
}
