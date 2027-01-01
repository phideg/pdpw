//! The editable document: text plus undo/redo history.
//!
//! Snapshots are full copies of the text. Store files are small enough that
//! this is simpler and more robust than a piece table or diff history; the
//! history is capped to bound memory.
//!
//! Document-owned plaintext is wiped on replacement, eviction, explicit scrub,
//! and drop. Other components may still hold their own plaintext copies.

use zeroize::{Zeroize as _, Zeroizing};

/// One undo state: the text at a point in time and the cursor byte offset.
#[derive(Clone, PartialEq, Eq)]
struct Snapshot {
    text: String,
    cursor: usize,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

/// Maximum number of undo snapshots kept.
const HISTORY_LIMIT: usize = 200;

/// An editable text document with undo/redo.
#[derive(Clone)]
pub struct Document {
    text: String,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Text as of the last recorded snapshot, used to coalesce edits into
    /// one undo step per typing burst.
    last_recorded: String,
    cursor: usize,
    /// Text as of the last save, used to tell whether the document has
    /// unsaved changes.
    saved: String,
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("text", &"[REDACTED]")
            .field("undo_len", &self.undo.len())
            .field("redo_len", &self.redo.len())
            .field("cursor", &self.cursor)
            .finish_non_exhaustive()
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        self.scrub();
    }
}

impl Document {
    /// Create a document from `text`, with an empty history.
    #[must_use]
    pub fn new(text: String) -> Self {
        Self {
            last_recorded: text.clone(),
            saved: text.clone(),
            text,
            undo: Vec::new(),
            redo: Vec::new(),
            cursor: 0,
        }
    }

    /// The current text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the text differs from the last saved state.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.text != self.saved
    }

    /// The cursor byte offset.
    #[must_use]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Mark the document as saved at the current text.
    pub fn mark_saved(&mut self) {
        self.saved.zeroize();
        self.saved.push_str(&self.text);
    }

    /// Wipe every copy of the plaintext held by this document: the text, the
    /// last-recorded baseline, and all undo/redo snapshots.
    ///
    /// Usually called once, on shutdown. Buffers are overwritten in place
    /// rather than replaced, so the wiped allocation is not left behind
    /// holding the old contents.
    pub fn scrub(&mut self) {
        self.text.zeroize();
        self.last_recorded.zeroize();
        self.saved.zeroize();
        self.undo.clear();
        self.redo.clear();
        self.cursor = 0;
    }

    /// Record the current text as an undo snapshot if it changed since the
    /// last record.
    ///
    /// Call before applying a new edit, and again after releasing the text
    /// edit focus so the next edit becomes a new undo step.
    pub fn record(&mut self) {
        if self.text == self.last_recorded {
            return;
        }
        let snapshot = Snapshot {
            text: self.last_recorded.clone(),
            cursor: self.cursor,
        };
        self.undo.push(snapshot);
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.last_recorded.zeroize();
        self.last_recorded.push_str(&self.text);
    }

    /// Replace the text from an external editor widget and update the cursor.
    ///
    /// Returns `true` if the text changed.
    pub fn sync_from_editor(&mut self, text: String, cursor: usize) -> bool {
        // Even an unchanged incoming buffer is a separate plaintext copy.
        let mut text = Zeroizing::new(text);
        self.cursor = cursor.min(text.len());
        if *text == self.text {
            return false;
        }
        self.text.zeroize();
        self.text = std::mem::take(&mut *text);
        true
    }

    /// Undo one step, returning `true` if there was something to undo.
    pub fn undo(&mut self) -> bool {
        self.record();
        let Some(mut previous) = self.undo.pop() else {
            return false;
        };
        let old_text = std::mem::replace(&mut self.text, std::mem::take(&mut previous.text));
        self.cursor = previous.cursor.min(self.text.len());
        self.redo.push(Snapshot {
            text: old_text,
            cursor: self.cursor,
        });
        self.last_recorded.zeroize();
        self.last_recorded.push_str(&self.text);
        true
    }

    /// Redo one step, returning `true` if there was something to redo.
    pub fn redo(&mut self) -> bool {
        let Some(mut next) = self.redo.pop() else {
            return false;
        };
        let old_text = std::mem::replace(&mut self.text, std::mem::take(&mut next.text));
        self.cursor = next.cursor.min(self.text.len());
        self.undo.push(Snapshot {
            text: old_text,
            cursor: self.cursor,
        });
        self.last_recorded.zeroize();
        self.last_recorded.push_str(&self.text);
        true
    }

    /// Whether undo is available.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.text != self.last_recorded
    }

    /// Whether redo is available.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_clears_all_document_state_and_can_be_repeated() {
        let mut doc = Document::new("original secret".to_owned());
        doc.sync_from_editor("first secret".to_owned(), 12);
        doc.record();
        doc.sync_from_editor("second secret".to_owned(), 13);
        doc.record();
        assert!(doc.undo());
        assert!(doc.can_undo());
        assert!(doc.can_redo());
        doc.scrub();
        doc.scrub();
        assert_eq!(doc.text(), "");
        assert_eq!(doc.cursor(), 0);
        assert!(!doc.is_dirty());
        assert!(!doc.can_undo());
        assert!(!doc.can_redo());
        assert_eq!(doc.saved, "");
        assert_eq!(doc.last_recorded, "");
    }

    #[test]
    fn history_is_capped_and_remains_usable_after_eviction() {
        let mut doc = Document::new("0".to_owned());
        for i in 1..=HISTORY_LIMIT + 1 {
            doc.sync_from_editor(i.to_string(), 0);
            doc.record();
        }
        assert_eq!(doc.undo.len(), HISTORY_LIMIT);
        for _ in 0..HISTORY_LIMIT {
            assert!(doc.undo());
        }
        assert_eq!(doc.text(), "1");
        assert!(!doc.undo());
        assert!(doc.redo());
        assert_eq!(doc.text(), "2");
    }

    #[test]
    fn debug_does_not_expose_document_or_history() {
        let mut doc = Document::new("original-secret".to_owned());
        doc.sync_from_editor("new-secret".to_owned(), 0);
        doc.record();
        let debug = format!("{doc:?}");
        assert!(!debug.contains("original-secret"));
        assert!(!debug.contains("new-secret"));
    }

    #[test]
    fn document_and_snapshot_have_drop_guards() {
        assert!(std::mem::needs_drop::<Document>());
        assert!(std::mem::needs_drop::<Snapshot>());
    }

    #[test]
    fn undo_and_redo_restore_text() {
        let mut doc = Document::new("one".to_string());
        doc.sync_from_editor("one two".to_string(), 7);
        doc.record();
        doc.sync_from_editor("one two three".to_string(), 13);
        doc.record();

        assert!(doc.undo());
        assert_eq!(doc.text(), "one two");
        assert!(doc.undo());
        assert_eq!(doc.text(), "one");
        assert!(!doc.undo());

        assert!(doc.redo());
        assert_eq!(doc.text(), "one two");
        assert!(doc.redo());
        assert_eq!(doc.text(), "one two three");
        assert!(!doc.redo());
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut doc = Document::new("a".to_string());
        doc.sync_from_editor("ab".to_string(), 2);
        doc.record();
        doc.sync_from_editor("abc".to_string(), 3);
        doc.record();
        assert!(doc.undo());
        assert_eq!(doc.text(), "ab");
        doc.sync_from_editor("abX".to_string(), 3);
        doc.record();
        assert!(!doc.can_redo());
        assert!(doc.undo());
        assert_eq!(doc.text(), "ab");
    }

    #[test]
    fn typing_burst_is_one_undo_step() {
        let mut doc = Document::new(String::new());
        doc.sync_from_editor("a".to_string(), 1);
        doc.sync_from_editor("ab".to_string(), 2);
        doc.sync_from_editor("abc".to_string(), 3);
        doc.record();
        assert!(doc.undo());
        assert_eq!(doc.text(), "");
        // "abc" was typed before any record(), so the first state is the
        // initial empty text and the whole burst collapses into one step.
        assert!(!doc.can_undo());
    }

    #[test]
    fn dirty_tracking_and_save() {
        let mut doc = Document::new("x".to_string());
        assert!(!doc.is_dirty());
        doc.sync_from_editor("xy".to_string(), 2);
        assert!(doc.is_dirty());
        doc.record();
        doc.mark_saved();
        assert!(!doc.is_dirty());

        // Undoing back to the saved text clears the dirty state again.
        doc.sync_from_editor("xyz".to_string(), 3);
        doc.record();
        assert!(doc.is_dirty());
        assert!(doc.undo());
        assert_eq!(doc.text(), "xy");
        assert!(!doc.is_dirty());
    }
}
