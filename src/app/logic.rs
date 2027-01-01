//! State transitions and commands for the app.
//!
//! Every method here is UI-free and testable without egui: the UI gathers
//! user intents into [`AppCommand`]s and passphrase submissions and calls
//! these methods.

use std::sync::mpsc::TryRecvError;
use std::thread;

use zeroize::Zeroizing;

use crate::app::document::Document;
use crate::app::{AppCommand, AppState, Mode, OpenStore, Phase, UnlockOutcome};
use crate::encryption::EncryptionError;
use crate::storage::{self, SharedPathLock, StorageError, StorePath};

impl AppState {
    /// Create a state awaiting the passphrase for `path`.
    #[must_use]
    pub fn new(path: crate::storage::StorePath) -> Self {
        Self {
            path,
            phase: Phase::PassphrasePrompt,
            mode: Mode::ReadOnly,
            passphrase: None,
            search: String::new(),
            search_hit: 0,
            search_select: None,
            prompt_error: None,
            unlocking_label: String::new(),
            create_confirmed: false,
            status: None,
            quit: false,
        }
    }

    /// The store path as an absolute path for display.
    ///
    /// Relative store paths (the default `./default.pdpw`) are joined onto the
    /// working directory so the status bar always shows where the file is.
    #[must_use]
    pub fn display_path(&self) -> String {
        let path = self.path.as_path();
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
        };
        absolute.display().to_string()
    }

    /// Whether the store file is missing and still needs the user's consent
    /// to be created.
    ///
    /// The UI asks the user before offering the passphrase prompt when this
    /// is true. Once the user confirmed (see [`Self::create_confirmed`]) the
    /// question is not asked again for that creation.
    #[must_use]
    pub fn needs_create(&self) -> bool {
        !self.path.as_path().exists() && !self.create_confirmed
    }

    /// Whether the store is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Open(_))
    }

    /// Whether the store is being decrypted on the worker thread.
    #[must_use]
    pub fn is_unlocking(&self) -> bool {
        matches!(self.phase, Phase::Unlocking(_))
    }

    /// Whether the open document has unsaved changes.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.document().is_some_and(Document::is_dirty)
    }

    /// The open document, if any.
    #[must_use]
    pub fn document(&self) -> Option<&Document> {
        match &self.phase {
            Phase::Open(store) => Some(&store.document),
            Phase::PassphrasePrompt | Phase::Unlocking(_) => None,
        }
    }

    /// Mutable access to the open document, if any.
    pub fn document_mut(&mut self) -> Option<&mut Document> {
        match &mut self.phase {
            Phase::Open(store) => Some(&mut store.document),
            Phase::PassphrasePrompt | Phase::Unlocking(_) => None,
        }
    }

    /// Attempt to unlock or create the store with `passphrase`.
    ///
    /// The key derivation and decryption run on a worker thread so the UI can
    /// show a progress indicator; the phase becomes [`Phase::Unlocking`].
    /// [`Self::poll_unlock`] moves to [`Phase::Open`] or back to the prompt
    /// with an error once the worker finishes. If the file does not exist, a
    /// new empty store encrypted with `passphrase` is created. On success the
    /// file is locked for the lifetime of the open store.
    ///
    /// Creating a file requires consent: if the file is missing and
    /// [`Self::create_confirmed`] is not set, nothing is written, the prompt
    /// shows the [`AppError::NotConfirmed`] message and the phase stays
    /// [`Phase::PassphrasePrompt`].
    pub fn unlock(&mut self, passphrase: String, lock: &SharedPathLock) {
        let path = self.path.clone();
        if !path.as_path().exists() && !self.create_confirmed {
            let err = crate::app::AppError::NotConfirmed(self.display_path());
            self.prompt_error = Some(err.to_string());
            return;
        }
        let create_confirmed = self.create_confirmed;
        self.create_confirmed = false;
        let lock = lock.clone();
        let passphrase = Zeroizing::new(passphrase);
        self.unlocking_label = if path.as_path().exists() {
            "Decrypting…".to_owned()
        } else {
            "Creating store…".to_owned()
        };
        self.prompt_error = None;
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = thread::Builder::new()
            .name("pdpw-unlock".to_owned())
            .spawn(move || {
                let outcome = unlock_worker(&path, passphrase, &lock, create_confirmed);
                let _ = tx.send(outcome);
            });
        if let Err(err) = spawned {
            self.prompt_error = Some(format!("failed to start unlock: {err}"));
            self.unlocking_label.clear();
            return;
        }
        self.phase = Phase::Unlocking(rx);
    }

    /// Check whether the worker thread has finished unlocking.
    ///
    /// Returns `true` if the phase changed (the UI should repaint). When the
    /// worker reports success the store opens; when it reports a failure the
    /// prompt reopens with the error.
    pub fn poll_unlock(&mut self) -> bool {
        let Phase::Unlocking(rx) = &self.phase else {
            return false;
        };
        match rx.try_recv() {
            Ok(UnlockOutcome::Opened {
                text,
                passphrase,
                guard,
            }) => {
                self.unlocking_label.clear();
                self.passphrase = Some(passphrase);
                self.phase = Phase::Open(OpenStore {
                    document: Document::new(text),
                    _guard: guard,
                });
                self.mode = Mode::ReadOnly;
                self.prompt_error = None;
                self.status = None;
                true
            }
            Ok(UnlockOutcome::Failed(err)) => {
                self.unlocking_label.clear();
                self.phase = Phase::PassphrasePrompt;
                self.prompt_error = Some(err);
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.unlocking_label.clear();
                self.phase = Phase::PassphrasePrompt;
                self.prompt_error = Some("failed to unlock the store".to_owned());
                true
            }
        }
    }

    /// Apply a command; returns `true` if the UI should repaint.
    pub fn apply(&mut self, command: AppCommand) -> bool {
        match command {
            AppCommand::None => false,
            AppCommand::Quit => {
                self.quit = true;
                true
            }
            AppCommand::ToggleEdit => self.toggle_edit(),
            AppCommand::Save => self.save(),
            AppCommand::Undo => self.undo(),
            AppCommand::Redo => self.redo(),
            AppCommand::SearchNext => self.search_next(),
            AppCommand::SearchPrev => self.search_prev(),
        }
    }

    fn toggle_edit(&mut self) -> bool {
        if !self.is_open() {
            return false;
        }
        self.mode = match self.mode {
            Mode::ReadOnly => Mode::Editing,
            Mode::Editing => Mode::ReadOnly,
        };
        self.status = None;
        if !self.mode.is_editing()
            && let Some(doc) = self.document_mut()
        {
            doc.record();
        }
        true
    }

    fn save(&mut self) -> bool {
        let Some(text) = self
            .document()
            .map(Document::text)
            .map(|text| Zeroizing::new(text.to_owned()))
        else {
            return false;
        };
        let Some(passphrase) = self.passphrase.as_deref() else {
            self.status = Some("no passphrase available".to_owned());
            return true;
        };
        match storage::write_text(self.path.as_path(), &text, passphrase) {
            Ok(()) => {
                if let Some(doc) = self.document_mut() {
                    doc.record();
                    doc.mark_saved();
                }
                self.status = Some(format!("saved {}", self.path));
            }
            Err(err) => self.status = Some(format!("save failed: {err}")),
        }
        true
    }

    /// Change the store passphrase from `old` to `new`.
    ///
    /// The old passphrase must be the one that currently opens the file: the
    /// file is re-read with it before anything is rewritten. The document is
    /// then saved with `new` and the in-memory passphrase is replaced. On
    /// failure nothing is changed and the error is returned for display.
    ///
    /// Only allowed while the document has no unsaved changes: rewriting the
    /// store would otherwise save them too. Save the changes first.
    pub fn change_passphrase(&mut self, old: &str, new: &str) -> Result<(), String> {
        let Some(text) = self
            .document()
            .map(Document::text)
            .map(|text| Zeroizing::new(text.to_owned()))
        else {
            return Err("no store is open".to_owned());
        };
        if self.is_dirty() {
            return Err("save your changes before changing the passphrase".to_owned());
        }
        let path = self.path.as_path();
        // Verify the old passphrase against the file itself. A wrong old
        // passphrase yields the same generic message as unlocking.
        match storage::read_text(path, old) {
            Ok(decrypted) => {
                let _text = Zeroizing::new(decrypted.text);
            }
            Err(StorageError::Encryption(EncryptionError::Decryption)) => {
                return Err("wrong passphrase".to_owned());
            }
            Err(err) => return Err(err.to_string()),
        }
        storage::write_text(path, &text, new).map_err(|err| format!("save failed: {err}"))?;
        self.passphrase = Some(Zeroizing::new(new.to_owned()));
        if let Some(doc) = self.document_mut() {
            doc.record();
            doc.mark_saved();
        }
        self.status = Some("passphrase changed".to_owned());
        Ok(())
    }

    fn undo(&mut self) -> bool {
        self.mode.is_editing() && self.document_mut().is_some_and(Document::undo)
    }

    fn redo(&mut self) -> bool {
        self.mode.is_editing() && self.document_mut().is_some_and(Document::redo)
    }
}

/// The blocking part of unlocking, run on the worker thread.
fn unlock_worker(
    path: &StorePath,
    passphrase: Zeroizing<String>,
    lock: &SharedPathLock,
    create_confirmed: bool,
) -> UnlockOutcome {
    let file = path.as_path();
    let guard = match lock.lock(file) {
        Ok(guard) => guard,
        Err(err) => return UnlockOutcome::Failed(err.to_string()),
    };
    let exists = match std::fs::symlink_metadata(file) {
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => return UnlockOutcome::Failed(storage::io_err(file, err).to_string()),
    };
    let text = if exists {
        match storage::read_text(file, &passphrase) {
            Ok(decrypted) => decrypted.text,
            Err(StorageError::Encryption(EncryptionError::Decryption)) => {
                return UnlockOutcome::Failed("wrong passphrase or corrupted file".to_owned());
            }
            Err(err) => return UnlockOutcome::Failed(err.to_string()),
        }
    } else {
        if !create_confirmed {
            return UnlockOutcome::Failed(
                crate::app::AppError::NotConfirmed(file.display().to_string()).to_string(),
            );
        }
        if let Err(err) = storage::create_text(file, "", &passphrase) {
            return UnlockOutcome::Failed(err.to_string());
        }
        String::new()
    };
    UnlockOutcome::Opened {
        text,
        passphrase,
        guard,
    }
}

#[cfg(test)]
mod worker_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn lock_is_acquired_before_creating_or_reading() {
        let root = std::env::temp_dir().join(format!("pdpw-worker-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = StorePath::new(root.join("store.pdpw")).unwrap();
        let lock = Arc::new(storage::PathLock::new());
        let _guard = lock.lock(path.as_path()).unwrap();
        let outcome = unlock_worker(&path, Zeroizing::new("pw".to_owned()), &lock, true);
        assert!(
            matches!(outcome, UnlockOutcome::Failed(ref error) if error.contains("already open"))
        );
        assert!(!path.as_path().exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn missing_store_needs_consent_even_in_worker() {
        let root = std::env::temp_dir().join(format!("pdpw-worker-consent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = StorePath::new(root.join("store.pdpw")).unwrap();
        let lock = Arc::new(storage::PathLock::new());
        let outcome = unlock_worker(&path, Zeroizing::new("pw".to_owned()), &lock, false);
        assert!(matches!(outcome, UnlockOutcome::Failed(_)));
        assert!(!path.as_path().exists());
    }
}
