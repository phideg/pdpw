//! State-machine tests for the app layer (no egui involved).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::storage::{PathLock, SharedPathLock, StorePath};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdpw-app-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn state_for(path: PathBuf) -> AppState {
    AppState::new(StorePath::new(path).expect("valid store path"))
}

/// Submit a passphrase and wait for the worker thread, like the UI does.
///
/// Agrees to creating the store file if it does not exist yet, as the
/// confirmation dialog does.
fn unlock_blocking(state: &mut AppState, passphrase: &str, lock: &SharedPathLock) {
    if state.needs_create() {
        state.create_confirmed = true;
    }
    state.unlock(passphrase.to_owned(), lock);
    while !state.poll_unlock() {
        std::thread::yield_now();
    }
}

#[test]
fn creates_and_unlocks_a_new_store_read_only() {
    let dir = temp_dir("create");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = state_for(path.clone());
    unlock_blocking(&mut state, "pass phrase", &lock);

    assert!(state.is_open());
    assert_eq!(state.mode, Mode::ReadOnly);
    assert!(path.exists(), "new store file created");
    assert_eq!(state.document().expect("open").text(), "");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wrong_passphrase_keeps_prompt_open_with_generic_error() {
    let dir = temp_dir("wrongpw");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    {
        let mut state = state_for(path.clone());
        unlock_blocking(&mut state, "correct", &lock);
        state
            .document_mut()
            .expect("open")
            .sync_from_editor("user: alice\npassword: hunter2\n".to_owned(), 0);
        state.apply(AppCommand::Save);
    }
    let mut state = state_for(path.clone());
    unlock_blocking(&mut state, "wrong", &lock);
    assert!(!state.is_open());
    assert_eq!(
        state.prompt_error.as_deref(),
        Some("wrong passphrase or corrupted file")
    );
    unlock_blocking(&mut state, "correct", &lock);
    assert!(state.is_open());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn edit_save_round_trip_persists_text() {
    let dir = temp_dir("save");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = state_for(path.clone());
    unlock_blocking(&mut state, "pw", &lock);
    assert_eq!(state.mode, Mode::ReadOnly);
    state.apply(AppCommand::Save);

    state.apply(AppCommand::ToggleEdit);
    assert_eq!(state.mode, Mode::Editing);
    state
        .document_mut()
        .expect("open")
        .sync_from_editor("user: bob\npassword: s3cret\n".to_owned(), 0);
    state.apply(AppCommand::Save);
    assert!(!state.document().expect("open").is_dirty());
    drop(state);

    let mut reopened = state_for(path.clone());
    unlock_blocking(&mut reopened, "pw", &lock);
    assert_eq!(
        reopened.document().expect("open").text(),
        "user: bob\npassword: s3cret\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn undo_redo_only_in_edit_mode() {
    let dir = temp_dir("undo");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = state_for(path.clone());
    unlock_blocking(&mut state, "pw", &lock);
    state.apply(AppCommand::ToggleEdit);
    {
        let doc = state.document_mut().expect("open");
        doc.sync_from_editor("a".to_owned(), 1);
        doc.record();
        doc.sync_from_editor("ab".to_owned(), 2);
        doc.record();
    }
    assert!(state.apply(AppCommand::Undo));
    assert_eq!(state.document().expect("open").text(), "a");
    assert!(state.apply(AppCommand::Redo));
    assert_eq!(state.document().expect("open").text(), "ab");

    state.apply(AppCommand::ToggleEdit);
    assert_eq!(state.mode, Mode::ReadOnly);
    assert!(!state.apply(AppCommand::Undo));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_cannot_be_opened_twice() {
    let dir = temp_dir("double");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut first = state_for(path.clone());
    unlock_blocking(&mut first, "pw", &lock);
    assert!(first.is_open());

    let mut second = state_for(path.clone());
    unlock_blocking(&mut second, "pw", &lock);
    assert!(!second.is_open(), "second open must be refused");
    assert!(
        second
            .prompt_error
            .as_deref()
            .is_some_and(|e| e.contains("already open"))
    );
    drop(first);
    unlock_blocking(&mut second, "pw", &lock);
    assert!(second.is_open(), "lock released after first closes");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opening_a_legacy_file_then_saving_converts_it() {
    const PASS: &str = "correct horse battery staple";
    let dir = temp_dir("legacy");
    let path = dir.join("store.pdpw");
    std::fs::copy("tests/legacy_age.pdpw", &path).expect("copy fixture");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = state_for(path.clone());
    unlock_blocking(&mut state, PASS, &lock);
    assert!(state.is_open(), "{:?}", state.prompt_error);
    assert_eq!(
        state.document().expect("open").text(),
        "user: alice\npassword: hunter2\n"
    );

    // Still the legacy format until a save happens.
    assert!(
        std::fs::read(&path)
            .expect("read")
            .starts_with(b"age-encryption.org/v1")
    );
    state.apply(AppCommand::Save);
    let bytes = std::fs::read(&path).expect("read");
    assert!(
        bytes.starts_with(b"PDPW\0\0\0"),
        "converted to current format"
    );
    drop(state);

    // The converted file opens with the new format and keeps the contents.
    let mut reopened = state_for(path.clone());
    unlock_blocking(&mut reopened, PASS, &lock);
    assert_eq!(
        reopened.document().expect("open").text(),
        "user: alice\npassword: hunter2\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unlocking_shows_progress_before_opening() {
    let dir = temp_dir("progress");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = state_for(path.clone());
    state.create_confirmed = true;
    state.unlock("pw".to_owned(), &lock);
    assert!(
        state.is_unlocking(),
        "phase is Unlocking right after submit"
    );
    assert!(!state.is_open());
    assert_ne!(state.unlocking_label, "");
    while !state.poll_unlock() {
        std::thread::yield_now();
    }
    assert!(state.is_open());
    assert_eq!(state.unlocking_label, "");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wrong_passphrase_returns_to_prompt_after_unlocking() {
    let dir = temp_dir("progress-wrong");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    {
        let mut state = state_for(path.clone());
        unlock_blocking(&mut state, "correct", &lock);
    }
    let mut state = state_for(path.clone());
    unlock_blocking(&mut state, "wrong", &lock);
    assert!(!state.is_open());
    assert!(!state.is_unlocking(), "back at the prompt");
    assert_eq!(
        state.prompt_error.as_deref(),
        Some("wrong passphrase or corrupted file")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn change_passphrase_requires_the_old_one() {
    let dir = temp_dir("changepw-wrong");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = state_for(path.clone());
    unlock_blocking(&mut state, "old-pw", &lock);
    assert_eq!(
        state.change_passphrase("wrong", "new-pw"),
        Err("wrong passphrase".to_owned())
    );
    drop(state);

    let mut reopened = state_for(path);
    unlock_blocking(&mut reopened, "old-pw", &lock);
    assert!(reopened.is_open());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn change_passphrase_rewrites_the_store() {
    let dir = temp_dir("changepw-ok");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = state_for(path.clone());
    unlock_blocking(&mut state, "old-pw", &lock);
    state
        .document_mut()
        .expect("open")
        .sync_from_editor("user: alice\n".to_owned(), 0);
    state.document_mut().expect("open").record();
    assert!(state.is_dirty());
    assert_eq!(
        state.change_passphrase("old-pw", "new-pw"),
        Err("save your changes before changing the passphrase".to_owned())
    );
    state.apply(AppCommand::Save);
    assert!(!state.is_dirty());
    state.change_passphrase("old-pw", "new-pw").expect("change");
    assert_eq!(state.status.as_deref(), Some("passphrase changed"));
    drop(state);

    let mut old = state_for(path.clone());
    unlock_blocking(&mut old, "old-pw", &lock);
    assert!(!old.is_open(), "old passphrase no longer works");
    drop(old);

    let mut new = state_for(path);
    unlock_blocking(&mut new, "new-pw", &lock);
    assert!(new.is_open());
    assert_eq!(new.document().expect("open").text(), "user: alice\n");
    // A save after the change uses the new passphrase.
    new.apply(AppCommand::ToggleEdit);
    new.document_mut()
        .expect("open")
        .sync_from_editor("user: bob\n".to_owned(), 0);
    new.apply(AppCommand::Save);
    drop(new);

    let mut again = state_for(dir.join("store.pdpw"));
    unlock_blocking(&mut again, "new-pw", &lock);
    assert_eq!(again.document().expect("open").text(), "user: bob\n");
    let _ = std::fs::remove_dir_all(&dir);
}

fn state_with_text(tag: &str, text: &str) -> (AppState, SharedPathLock, PathBuf) {
    let dir = temp_dir(tag);
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = state_for(path.clone());
    unlock_blocking(&mut state, "pw", &lock);
    state
        .document_mut()
        .expect("open")
        .sync_from_editor(text.to_owned(), 0);
    (state, lock, dir)
}

/// Setting a needle selects the first hit once; stepping moves through the
/// hits and wraps around in both directions.
#[test]
fn search_steps_through_hits() {
    let (mut state, _lock, dir) = state_with_text("search-step", "one two one three one");
    let hits: Vec<_> = state.search_ranges().into_iter().collect::<Vec<_>>();
    assert!(hits.is_empty(), "no needle, no hits");

    state.set_search("one".to_owned());
    assert_eq!(state.search_progress(), Some((1, 3)));
    assert_eq!(state.take_search_select(), Some(0..3), "first hit selected");
    assert_eq!(state.take_search_select(), None, "selection is one-shot");

    assert!(state.search_next());
    assert_eq!(state.search_hit(), 1);
    assert_eq!(state.take_search_select(), Some(8..11));
    assert!(state.search_next());
    assert_eq!(state.take_search_select(), Some(18..21));
    assert!(state.search_next(), "wraps to the first hit");
    assert_eq!(state.search_hit(), 0);
    assert_eq!(state.take_search_select(), Some(0..3));

    assert!(state.search_prev(), "wraps back to the last hit");
    assert_eq!(state.search_hit(), 2);
    assert_eq!(state.take_search_select(), Some(18..21));
    assert_eq!(state.current_hit(), Some(18..21));

    state.apply(AppCommand::SearchNext);
    assert_eq!(state.search_hit(), 0);
    state.apply(AppCommand::SearchPrev);
    assert_eq!(state.search_hit(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A needle without hits selects nothing and stepping is a no-op.
#[test]
fn search_without_hits_selects_nothing() {
    let (mut state, _lock, dir) = state_with_text("search-none", "user: alice\n");
    state.set_search("missing".to_owned());
    assert_eq!(state.search_progress(), None);
    assert_eq!(state.current_hit(), None);
    assert_eq!(state.take_search_select(), None);
    assert!(!state.search_next());
    assert!(!state.search_prev());
    assert_eq!(state.take_search_select(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Changing the needle resets to the first hit of the new needle.
#[test]
fn search_resets_when_needle_changes() {
    let (mut state, _lock, dir) = state_with_text("search-reset", "ab ab cd cd");
    state.set_search("cd".to_owned());
    assert_eq!(state.take_search_select(), Some(6..8));
    state.set_search("ab".to_owned());
    assert_eq!(state.search_hit(), 0);
    assert_eq!(state.take_search_select(), Some(0..2));
    // Setting the same needle again is a no-op and does not re-select.
    state.search_next();
    assert_eq!(state.take_search_select(), Some(3..5));
    state.set_search("ab".to_owned());
    assert_eq!(state.search_hit(), 1);
    assert_eq!(state.take_search_select(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A missing store is not created unless the user confirmed it.
#[test]
fn missing_store_requires_confirmation_before_creating() {
    let dir = temp_dir("confirm");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = state_for(path.clone());
    assert!(state.needs_create());

    state.unlock("pw".to_owned(), &lock);
    assert!(!state.is_unlocking(), "no worker started without consent");
    assert!(!state.is_open());
    assert!(!path.exists(), "no file written without consent");
    assert!(
        state
            .prompt_error
            .as_deref()
            .is_some_and(|err| err.contains("does not exist")),
        "prompt shows the refusal: {:?}",
        state.prompt_error
    );

    // After consent the same submit creates the store.
    assert!(state.needs_create());
    state.create_confirmed = true;
    unlock_blocking(&mut state, "pw", &lock);
    assert!(state.is_open());
    assert!(path.exists(), "file created after consent");
    assert!(!state.needs_create());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The consent flag is for one creation only: it is cleared on submit, so a
/// second missing-store unlock needs a fresh confirmation.
#[test]
fn consent_flag_resets_after_unlock_attempt() {
    let dir = temp_dir("confirm-reset");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = state_for(path.clone());
    state.create_confirmed = true;
    state.unlock("pw".to_owned(), &lock);
    assert!(!state.create_confirmed);
    while !state.poll_unlock() {
        std::thread::yield_now();
    }
    assert!(state.is_open());
    drop(state);

    // A different missing path without consent is refused again.
    let other = dir.join("other.pdpw");
    let mut state = state_for(other.clone());
    state.unlock("pw".to_owned(), &lock);
    assert!(!other.exists());
    assert!(state.prompt_error.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn display_path_makes_relative_paths_absolute() {
    let path = std::env::temp_dir().join("store.pdpw");
    let expected = path.display().to_string();
    let absolute = AppState::new(StorePath::new(path).expect("valid"));
    assert_eq!(absolute.display_path(), expected);

    let relative = AppState::new(StorePath::new("default.pdpw").expect("valid"));
    let shown = relative.display_path();
    assert!(Path::new(&shown).is_absolute(), "{shown}");
    assert!(shown.ends_with("default.pdpw"), "{shown}");
}
