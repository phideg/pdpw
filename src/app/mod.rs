//! Application state and orchestration for the pdpw editor.
//!
//! The state machine is:
//!
//! ```text
//! PassphrasePrompt ──submit──▶ Unlocking ──ok──▶ ReadOnly ──toggle──▶ Editing
//!        ▲                        │               │                   │
//!        └──── wrong passphrase ──┘               └─── save/quit ─────┘
//! ```
//!
//! Unlocking runs the key derivation and decryption on a worker thread so the
//! UI stays responsive and can show a progress indicator.
//!
//! Read-only is the default mode. The passphrase is held in memory (zeroized
//! on drop) while the store is open so saves do not need to re-prompt.

pub mod document;
mod logic;
pub mod scrub;
mod search;
#[cfg(test)]
mod tests;

use std::sync::mpsc::Receiver;

use zeroize::Zeroizing;

use crate::app::document::Document;
use crate::storage::{self, LockGuard, StorePath};

/// Errors surfaced to the user as messages.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// Creating a store needs consent (see [`AppState::create_confirmed`]).
    #[error("{} does not exist; confirm before creating a new store", .0)]
    NotConfirmed(String),
    /// Storage failure.
    #[error(transparent)]
    Storage(#[from] storage::StorageError),
    /// Path lock failure.
    #[error(transparent)]
    Lock(#[from] storage::LockError),
    /// Path validation failure.
    #[error(transparent)]
    Path(#[from] storage::PathError),
}

/// The editor mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Read-only: the editor is visible and selectable, but not editable.
    ReadOnly,
    /// Editing: text can be changed and saved.
    Editing,
}

impl Mode {
    /// Whether this mode accepts edits.
    #[must_use]
    pub const fn is_editing(self) -> bool {
        matches!(self, Self::Editing)
    }
}

/// What the UI asks the app to do this frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AppCommand {
    /// Do nothing.
    #[default]
    None,
    /// Toggle edit mode.
    ToggleEdit,
    /// Save the current document.
    Save,
    /// Undo one step.
    Undo,
    /// Redo one step.
    Redo,
    /// Move to the next search hit.
    SearchNext,
    /// Move to the previous search hit.
    SearchPrev,
    /// Quit the application.
    Quit,
}

/// The unlocked store: the document plus the lock held for its lifetime.
pub struct OpenStore {
    /// The editable document.
    pub document: Document,
    /// Kept alive while the store is open; dropped on close.
    _guard: LockGuard,
}

/// The result of the worker thread's unlock attempt.
pub enum UnlockOutcome {
    /// The store was decrypted (or created) and locked.
    Opened {
        text: String,
        passphrase: Zeroizing<String>,
        guard: LockGuard,
    },
    /// The attempt failed; the prompt reopens with this error.
    Failed(String),
}

/// The app's top-level phase.
pub enum Phase {
    /// Waiting for the passphrase to open or create the store.
    PassphrasePrompt,
    /// The passphrase was accepted and the store is being decrypted on a
    /// worker thread.
    Unlocking(Receiver<UnlockOutcome>),
    /// The store is open and can be shown.
    Open(OpenStore),
}

/// The application state shared with the UI layer.
pub struct AppState {
    /// The store file path.
    pub path: StorePath,
    /// The current phase.
    pub phase: Phase,
    /// The current mode.
    pub mode: Mode,
    /// The passphrase after a successful unlock, held in memory (zeroized).
    passphrase: Option<Zeroizing<String>>,
    /// The search needle, typed in the header.
    pub search: String,
    /// Index of the current search hit (into the hits of `search`).
    pub(crate) search_hit: usize,
    /// The byte range of the current search hit, for the editor to select
    /// (and thereby move the cursor to) on the next frame.
    pub(crate) search_select: Option<std::ops::Range<usize>>,
    /// Error from the last unlock attempt, shown in the passphrase prompt.
    pub prompt_error: Option<String>,
    /// Progress label shown while unlocking, e.g. `"Decrypting …"`.
    pub unlocking_label: String,
    /// Whether the user agreed to create a missing store file.
    ///
    /// The UI asks before the passphrase prompt and sets this on consent;
    /// [`AppState::unlock`] refuses to create a file without it.
    pub create_confirmed: bool,
    /// A transient status message shown in the status bar.
    pub status: Option<String>,
    /// Whether the app should close.
    pub quit: bool,
}
