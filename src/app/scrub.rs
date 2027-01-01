//! Scrubbing the editor's plaintext on exit.
//!
//! The plaintext of an open store lives in the `Document` (and in the
//! `TextEdit` buffer while a frame is being drawn). This module wipes those
//! buffers so the text does not survive the process in freed memory.

use zeroize::Zeroize as _;

use crate::app::{AppState, Phase};

impl AppState {
    /// Wipe the store plaintext held in memory.
    ///
    /// Called when the app is shutting down. The document text, the search
    /// needle, and the passphrase are overwritten; the store is left open
    /// (in `Phase::Open`) with an empty document, so the lock is still held
    /// until the state is dropped.
    pub fn scrub(&mut self) {
        if let Phase::Open(store) = &mut self.phase {
            store.document.scrub();
        }
        self.search.zeroize();
        if let Some(passphrase) = self.passphrase.as_mut() {
            passphrase.zeroize();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::app::{AppCommand, Mode};
    use crate::storage::{PathLock, StorePath};

    #[test]
    fn scrub_empties_the_document_and_search() {
        let dir = std::env::temp_dir().join(format!("pdpw-scrub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("store.pdpw");
        let lock = Arc::new(PathLock::new());
        let mut state = AppState::new(StorePath::new(path).expect("valid"));
        state.create_confirmed = true;
        state.unlock("secret-passphrase".to_owned(), &lock);
        while !state.poll_unlock() {
            std::thread::yield_now();
        }
        state.apply(AppCommand::ToggleEdit);
        state
            .document_mut()
            .expect("open")
            .sync_from_editor("user: alice\npassword: hunter2\n".to_owned(), 0);
        state.search = "alice".to_owned();
        assert_eq!(state.mode, Mode::Editing);

        state.scrub();

        assert_eq!(state.document().expect("open").text(), "");
        assert_eq!(state.search, "");
        assert!(state.is_open(), "store stays open; the lock is still held");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
