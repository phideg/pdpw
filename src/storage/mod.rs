//! File discovery, path locking, and reading/writing `.pdpw` files.
//!
//! Reading and writing are thin wrappers around [`crate::encryption`]; this
//! module owns the filesystem concerns: resolving the path, refusing to open
//! the same file twice in one process, and restricting the file's mode on
//! write. The on-disk format is documented in [`crate::encryption`].

mod lock;
mod path;

pub use lock::{LockError, LockGuard, PathLock, SharedPathLock};
pub use path::{
    DEFAULT_DIR_NAME, DEFAULT_FILE_NAME, PathError, StorePath, default_store_candidates,
    default_store_path, home_default_dir, pick_default_store, resolve_store_path,
    store_candidates_in, user_home,
};

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use zeroize::Zeroize as _;

use crate::encryption::{self, EncryptionError, OpenedFile, Sealed};

/// Maximum accepted encrypted store size (256 MiB).
///
/// This is checked before allocating/reading file contents. The cap is
/// intentionally generous for text stores while bounding hostile inputs.
pub const MAX_STORE_FILE_SIZE: u64 = 256 * 1024 * 1024;

/// Errors from reading or writing a store file.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// The encryption layer rejected the file or the passphrase.
    #[error(transparent)]
    Encryption(#[from] EncryptionError),
    /// A filesystem operation failed.
    #[error("i/o error on {path}: {source}")]
    Io {
        /// The path involved in the failed operation.
        path: String,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The file exceeds the maximum accepted encrypted size.
    #[error("store file exceeds the maximum size of {0} bytes")]
    TooLarge(u64),
    /// The file is not valid UTF-8 text after decryption.
    #[error("decrypted contents are not valid UTF-8")]
    NotUtf8,
}

/// A `.pdpw` file decrypted to text.
pub struct Decrypted {
    /// The plaintext text.
    pub text: String,
}

impl std::fmt::Debug for Decrypted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decrypted")
            .field("text", &"<redacted>")
            .finish()
    }
}

/// Read and decrypt `path`.
///
/// The returned plaintext must be valid UTF-8 because the store is a text
/// editor; anything else is rejected with [`StorageError::NotUtf8`]. Final
/// component symlinks are rejected, and files larger than
/// [`MAX_STORE_FILE_SIZE`] are rejected before reading their contents.
pub fn read_text(path: &Path, passphrase: &str) -> Result<Decrypted, StorageError> {
    reject_symlink(path)?;
    let mut file = fs::File::open(path).map_err(|source| io_err(path, source))?;
    let metadata = file.metadata().map_err(|source| io_err(path, source))?;
    if metadata.len() > MAX_STORE_FILE_SIZE {
        return Err(StorageError::TooLarge(MAX_STORE_FILE_SIZE));
    }
    // Limit the read too, in case the file grows after checking metadata.
    let capacity =
        usize::try_from(metadata.len()).map_err(|_| StorageError::TooLarge(MAX_STORE_FILE_SIZE))?;
    let mut bytes = Vec::with_capacity(capacity);
    std::io::Read::by_ref(&mut file)
        .take(MAX_STORE_FILE_SIZE + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| io_err(path, source))?;
    if bytes.len() as u64 > MAX_STORE_FILE_SIZE {
        bytes.zeroize();
        return Err(StorageError::TooLarge(MAX_STORE_FILE_SIZE));
    }
    let OpenedFile { plaintext } = encryption::open(&bytes, passphrase)?;
    let text = String::from_utf8(plaintext).map_err(|err| {
        let mut bytes = err.into_bytes();
        bytes.zeroize();
        StorageError::NotUtf8
    })?;
    Ok(Decrypted { text })
}

/// Encrypt `text` and write it to `path`.
///
/// The write is atomic: the ciphertext is written to a sibling temporary file
/// which is then renamed over the target. For a missing target, a hard link
/// publishes it without replacing an entry created concurrently. A missing
/// parent directory (e.g. `~/.pdpw` on first use) is created. Final-component
/// symlinks are rejected; this check is not race-free against another process
/// replacing the entry between the check and the rename.
pub fn write_text(path: &Path, text: &str, passphrase: &str) -> Result<(), StorageError> {
    write_text_inner(path, text, passphrase, false)
}

/// Create a new store without replacing an existing directory entry.
pub fn create_text(path: &Path, text: &str, passphrase: &str) -> Result<(), StorageError> {
    write_text_inner(path, text, passphrase, true)
}

fn write_text_inner(
    path: &Path,
    text: &str,
    passphrase: &str,
    create_only: bool,
) -> Result<(), StorageError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        #[cfg(unix)]
        let existed = parent.exists();
        fs::create_dir_all(parent).map_err(|source| io_err(parent, source))?;
        #[cfg(unix)]
        if !existed
            && parent
                .file_name()
                .is_some_and(|name| name == DEFAULT_DIR_NAME)
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                .map_err(|source| io_err(parent, source))?;
        }
    }
    let exists = reject_symlink(path)?;
    let Sealed { mut bytes } = encryption::seal(text.as_bytes(), passphrase)?;
    if bytes.len() as u64 > MAX_STORE_FILE_SIZE {
        bytes.zeroize();
        return Err(StorageError::TooLarge(MAX_STORE_FILE_SIZE));
    }
    let tmp = write_temp(path, &bytes);
    bytes.zeroize();
    let tmp = tmp?;
    if create_only || !exists {
        // Linking the fully written sibling is atomic and fails if any entry,
        // including a dangling symlink, appeared at the destination.
        fs::hard_link(&tmp.0, path).map_err(|source| io_err(path, source))?;
    } else {
        // Never intentionally replace a symlink with a regular file.
        reject_symlink(path)?;
        fs::rename(&tmp.0, path).map_err(|source| io_err(path, source))?;
    }
    Ok(())
}

/// Reject a final-component symlink (including a dangling one).
fn reject_symlink(path: &Path) -> Result<bool, StorageError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(io_err(
            path,
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "store path is a symlink"),
        )),
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(io_err(path, err)),
    }
}

/// Removes a temporary file on every exit path, including failed writes.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Write `contents` to an exclusively created, unique sibling of `path`.
fn write_temp(path: &Path, contents: &[u8]) -> Result<TempFile, StorageError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(
            ".tmp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let tmp = PathBuf::from(name);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = match options.open(&tmp) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(io_err(&tmp, err)),
        };
        let guard = TempFile(tmp);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|source| io_err(&guard.0, source))?;
        }
        let result = file.write_all(contents).and_then(|()| file.sync_all());
        drop(file);
        result.map_err(|source| io_err(&guard.0, source))?;
        return Ok(guard);
    }
}

/// Check that `path` exists and is a regular file.
pub fn ensure_file(path: &Path) -> Result<(), StorageError> {
    let meta = fs::metadata(path).map_err(|source| io_err(path, source))?;
    if meta.is_file() {
        Ok(())
    } else {
        Err(io_err(
            path,
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"),
        ))
    }
}

/// Wrap an I/O error with the path it occurred on.
pub(crate) fn io_err(path: &Path, source: std::io::Error) -> StorageError {
    StorageError::Io {
        path: path.display().to_string(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_text_creates_the_store_directory() {
        let root = std::env::temp_dir().join(format!("pdpw-store-dir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join(DEFAULT_DIR_NAME);
        let file = dir.join(DEFAULT_FILE_NAME);
        write_text(&file, "hello", "pw").expect("write creates the directory");
        let opened = read_text(&file, "pw").expect("read back");
        assert_eq!(opened.text, "hello");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&dir).expect("dir").permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "store directory must be owner-only");
        }
        let _ = fs::remove_dir_all(&root);
    }
    #[test]
    fn oversized_store_is_rejected_before_decryption() {
        let root = std::env::temp_dir().join(format!("pdpw-large-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("store.pdpw");
        let file = fs::File::create(&path).unwrap();
        file.set_len(MAX_STORE_FILE_SIZE + 1).unwrap();
        assert!(matches!(
            read_text(&path, "pw"),
            Err(StorageError::TooLarge(_))
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn decrypted_debug_redacts_text() {
        let value = Decrypted {
            text: "sensitive test value".to_owned(),
        };
        assert!(!format!("{value:?}").contains(&value.text));
    }

    #[test]
    fn temp_files_are_exclusive_and_cleaned_up() {
        let root = std::env::temp_dir().join(format!("pdpw-temp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let target = root.join("store.pdpw");
        let legacy = root.join("store.pdpw.tmp");
        fs::write(&legacy, b"do not touch").unwrap();
        let first = write_temp(&target, b"one").unwrap();
        let second = write_temp(&target, b"two").unwrap();
        assert_ne!(first.0, second.0);
        assert_eq!(fs::read(&first.0).unwrap(), b"one");
        assert_eq!(fs::read(&legacy).unwrap(), b"do not touch");
        let first_path = first.0.clone();
        drop(first);
        drop(second);
        assert!(!first_path.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn create_never_overwrites_existing_store() {
        let root = std::env::temp_dir().join(format!("pdpw-create-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let target = root.join("store.pdpw");
        fs::write(&target, b"existing").unwrap();
        assert!(create_text(&target, "new", "pw").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"existing");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_store_is_rejected_without_modifying_link_or_target() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("pdpw-symlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let target = root.join("target");
        let link = root.join("store.pdpw");
        fs::write(&target, b"existing").unwrap();
        symlink(&target, &link).unwrap();
        assert!(write_text(&link, "new", "pw").is_err());
        assert!(read_text(&link, "pw").is_err());
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&target).unwrap(), b"existing");
        fs::remove_file(&target).unwrap();
        assert!(create_text(&link, "new", "pw").is_err());
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let _ = fs::remove_dir_all(root);
    }
}
