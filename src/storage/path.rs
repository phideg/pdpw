//! Store path resolution: the default store locations and path validation.
//!
//! A [`StorePath`] is a newtype over a path that is known to end in the
//! `.pdpw` extension. All filesystem entry points take a `StorePath`, so a
//! raw string can never reach the crypto layer by accident.
//!
//! With no explicit file argument, pdpw looks for the default store in this
//! order:
//!
//! 1. `~/.pdpw/default.pdpw`
//! 2. `./default.pdpw` (the working directory)
//! 3. `~/.pdpw/default.pdpw` is created if neither exists.

use std::path::{Path, PathBuf};

/// The default store file name.
pub const DEFAULT_FILE_NAME: &str = "default.pdpw";

/// The directory under the user's home that holds the default store.
pub const DEFAULT_DIR_NAME: &str = ".pdpw";

/// A validated path to a `.pdpw` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorePath(PathBuf);

impl StorePath {
    /// Validate `path` as a store path.
    ///
    /// Fails if the path has no file name or does not end in `.pdpw`.
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, PathError> {
        let path = path.into();
        let has_pdpw_ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdpw"));
        if !has_pdpw_ext || path.file_name().is_none() {
            return Err(PathError::NotPdpw(path));
        }
        Ok(Self(path))
    }

    /// The underlying path.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.0
    }

    /// Consume into the underlying path.
    #[must_use]
    pub fn into_path_buf(self) -> PathBuf {
        self.0
    }
}

impl std::fmt::Display for StorePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.display().fmt(f)
    }
}

/// Errors from validating a store path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    /// The path does not name a `.pdpw` file.
    #[error("{0}: store files must end in .pdpw")]
    NotPdpw(PathBuf),
}

/// Resolve the CLI argument (or its absence) into a store path.
///
/// An explicit argument is validated and used as-is. Without one this is
/// [`default_store_path`]; `Cli::store_path` picks the first existing
/// candidate from [`default_store_candidates`] instead.
pub fn resolve_store_path(arg: Option<&Path>) -> Result<StorePath, PathError> {
    match arg {
        Some(path) => StorePath::new(path.to_path_buf()),
        None => Ok(default_store_path()),
    }
}

/// The default store path: `~/.pdpw/default.pdpw`.
///
/// Falls back to `./default.pdpw` when the home directory cannot be
/// determined (no `$HOME` and no passwd entry).
#[must_use]
pub fn default_store_path() -> StorePath {
    default_store_candidates()
        .into_iter()
        .next()
        .unwrap_or_else(|| StorePath(PathBuf::from(DEFAULT_FILE_NAME)))
}

/// The user's home directory, from the environment.
///
/// `$HOME` on Unix; `%USERPROFILE%` on Windows (where `HOME` is normally not
/// set). An empty value counts as unset.
#[must_use]
pub fn user_home() -> Option<PathBuf> {
    let lookup = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        lookup("USERPROFILE").or_else(|| lookup("HOME"))
    } else {
        lookup("HOME").or_else(|| lookup("USERPROFILE"))
    }
}

/// The default store locations to search when no file argument is given, in
/// priority order: `~/.pdpw/default.pdpw`, then `./default.pdpw`.
#[must_use]
pub fn default_store_candidates() -> Vec<StorePath> {
    let home = user_home();
    store_candidates_in(home.as_deref())
}

/// `~/.pdpw`, the directory that holds the user's default store.
#[must_use]
pub fn home_default_dir() -> Option<PathBuf> {
    Some(user_home()?.join(DEFAULT_DIR_NAME))
}

/// The default store candidates given a home directory: `<home>/.pdpw` first,
/// then `./default.pdpw`. Without a home only the working-directory store is
/// a candidate.
#[must_use]
pub fn store_candidates_in(home: Option<&Path>) -> Vec<StorePath> {
    let mut candidates = Vec::with_capacity(2);
    if let Some(home) = home {
        candidates.push(StorePath(
            home.join(DEFAULT_DIR_NAME).join(DEFAULT_FILE_NAME),
        ));
    }
    candidates.push(StorePath(PathBuf::from(DEFAULT_FILE_NAME)));
    candidates
}

/// Pick the default store: the first existing candidate, else the preferred
/// default (`<home>/.pdpw/default.pdpw`, or `./default.pdpw` without a home).
#[must_use]
pub fn pick_default_store(home: Option<&Path>, cwd: &Path) -> StorePath {
    let candidates = store_candidates_in(home);
    let exists = |candidate: &StorePath| {
        let path = candidate.as_path();
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        };
        absolute.exists()
    };
    candidates
        .iter()
        .find(|candidate| exists(candidate))
        .cloned()
        .unwrap_or_else(|| candidates[0].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_pdpw_extension() {
        assert!(StorePath::new("default.pdpw").is_ok());
        assert!(StorePath::new("dir/foo.PDPW").is_ok());
        let absolute = std::env::temp_dir().join("foo.PDPW");
        assert!(StorePath::new(absolute).is_ok());
    }

    #[test]
    fn rejects_other_extensions_and_bare_extension() {
        assert!(StorePath::new("default.txt").is_err());
        assert!(StorePath::new("default").is_err());
        assert!(StorePath::new(".pdpw").is_err());
    }

    #[test]
    fn candidates_put_home_store_first_then_cwd() {
        let candidates = default_store_candidates();
        assert_eq!(candidates.len(), 2);
        if let Some(dir) = home_default_dir() {
            assert!(dir.ends_with(".pdpw"));
            assert_eq!(candidates[0].as_path(), dir.join("default.pdpw"));
        }
        assert_eq!(candidates[1].as_path(), Path::new("default.pdpw"));
    }

    #[test]
    fn default_ignores_explicit_argument_shape() {
        // An explicit file is validated, not searched for.
        assert!(resolve_store_path(Some(Path::new("elsewhere.pdpw"))).is_ok());
        assert!(resolve_store_path(Some(Path::new("notes.txt"))).is_err());
    }

    #[test]
    fn pick_default_store_prefers_home_then_cwd_then_home() {
        let root = std::env::temp_dir().join(format!("pdpw-pick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let cwd = root.join("cwd");
        std::fs::create_dir_all(&home).expect("home");
        std::fs::create_dir_all(&cwd).expect("cwd");
        let home_store = home.join(".pdpw").join(DEFAULT_FILE_NAME);
        let cwd_store = cwd.join(DEFAULT_FILE_NAME);

        // Nothing exists: the home store is chosen (to be created on unlock).
        assert_eq!(pick_default_store(Some(&home), &cwd).as_path(), home_store);

        // Only the CWD store exists: it is used (as the relative
        // `default.pdpw` in the working directory).
        std::fs::write(&cwd_store, b"x").expect("cwd store");
        assert_eq!(
            pick_default_store(Some(&home), &cwd).as_path(),
            Path::new(DEFAULT_FILE_NAME)
        );

        // The home store exists too: it wins.
        std::fs::create_dir_all(home.join(".pdpw")).expect("dir");
        std::fs::write(&home_store, b"x").expect("home store");
        assert_eq!(pick_default_store(Some(&home), &cwd).as_path(), home_store);

        // No home directory: the CWD store is the only candidate.
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).expect("empty");
        assert_eq!(
            pick_default_store(None, &empty).as_path(),
            std::path::Path::new(DEFAULT_FILE_NAME)
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
