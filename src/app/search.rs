//! Searching the open document: hits, stepping through them, and the byte
//! range the editor should select (moving the cursor there).

use std::ops::Range;

use crate::app::AppState;
use crate::search::find_ranges;

impl AppState {
    /// Set the search needle, resetting the current hit to the first match.
    ///
    /// `search_select` is set to the first hit so the editor moves its cursor
    /// there. Setting the same needle again is a no-op.
    pub fn set_search(&mut self, needle: String) {
        if needle == self.search {
            return;
        }
        self.search = needle;
        self.set_search_changed();
    }

    /// The needle text was edited: re-evaluate the hits and select the first.
    pub fn set_search_changed(&mut self) {
        self.search_hit = 0;
        self.search_select = self.search_ranges().into_iter().next();
    }

    /// The byte ranges of all search hits in the current text.
    #[must_use]
    pub fn search_ranges(&self) -> Vec<Range<usize>> {
        match self.document() {
            Some(doc) => find_ranges(doc.text(), &self.search),
            None => Vec::new(),
        }
    }

    /// Move to the next search hit, wrapping around. Returns whether a hit
    /// was found.
    pub fn search_next(&mut self) -> bool {
        self.step_search(true)
    }

    /// Move to the previous search hit, wrapping around. Returns whether a
    /// hit was found.
    pub fn search_prev(&mut self) -> bool {
        self.step_search(false)
    }

    fn step_search(&mut self, forward: bool) -> bool {
        let ranges = self.search_ranges();
        if ranges.is_empty() {
            self.search_hit = 0;
            self.search_select = None;
            return false;
        }
        let count = ranges.len();
        let current = self.search_hit.min(count - 1);
        // The first step after setting a needle keeps the first hit selected.
        let next = if forward {
            (current + 1) % count
        } else {
            (current + count - 1) % count
        };
        self.search_hit = next;
        self.search_select = Some(ranges[next].clone());
        true
    }

    /// Take the pending selection: the byte range the editor should select
    /// (and scroll into view) on this frame. `None` when there is nothing to
    /// select.
    pub fn take_search_select(&mut self) -> Option<Range<usize>> {
        self.search_select.take()
    }

    /// The index of the current hit, for painting it differently.
    #[must_use]
    pub fn search_hit(&self) -> usize {
        self.search_hit
    }

    /// The byte range of the current hit, or `None` when there are no hits.
    #[must_use]
    pub fn current_hit(&self) -> Option<Range<usize>> {
        let ranges = self.search_ranges();
        let last = ranges.len().checked_sub(1)?;
        ranges.into_iter().nth(self.search_hit.min(last))
    }

    /// Number of search hits and the 1-based position of the current hit.
    #[must_use]
    pub fn search_progress(&self) -> Option<(usize, usize)> {
        let count = self.search_ranges().len();
        (count > 0).then(|| (self.search_hit.min(count - 1) + 1, count))
    }
}
