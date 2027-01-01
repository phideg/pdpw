//! End-of-process cleanup: scrub sensitive state and clear the clipboard.
//!
//! pdpw used to install a forwarding `GlobalAlloc` that overwrote freed memory
//! with `0xFF`. This crate forbids `unsafe`, so a custom allocator cannot be
//! registered. Instead, secrets are wrapped in `zeroize` types and dropped as
//! soon as they are no longer needed, and this module wipes the buffers that
//! would otherwise outlive the app:
//!
//! - the editor text in [`crate::app::AppState::scrub`];
//! - the clipboard on exit via [`clear_clipboard`], unless the user passed
//!   `--skip-clipboard-cleanup`.
//!
//! Note that `zeroize` is best-effort: the compiler is not prevented from
//! optimizing away a write to memory that is never read again, so a copy of a
//! secret could in principle survive in freed heap memory or in swap.

use arboard::Clipboard;

/// Errors from clearing the clipboard on exit.
#[derive(Debug, thiserror::Error)]
pub enum CleanupError {
    /// The clipboard could not be opened.
    #[error("could not access the clipboard: {0}")]
    Open(#[source] arboard::Error),
    /// The clipboard could not be cleared.
    #[error("could not clear the clipboard: {0}")]
    Clear(#[source] arboard::Error),
}

/// Clear the OS clipboard.
///
/// Best-effort: a failure is reported to the caller, which logs it instead of
/// failing the exit status.
pub fn clear_clipboard() -> Result<(), CleanupError> {
    let mut clipboard = Clipboard::new().map_err(CleanupError::Open)?;
    clipboard.clear().map_err(CleanupError::Clear)
}

/// The end-of-process cleanup, run after the UI has closed.
///
/// Clears the clipboard unless `skip_clipboard` is set. Errors are returned for
/// the caller to report; they never abort cleanup that has already happened.
pub fn on_exit(skip_clipboard: bool) -> Result<(), CleanupError> {
    if skip_clipboard {
        return Ok(());
    }
    clear_clipboard()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_flag_skips_clipboard() {
        assert!(on_exit(true).is_ok());
    }
}
