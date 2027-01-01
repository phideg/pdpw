//! The text editor widget: a `TextEdit` with keyword-highlighting layouter.
//!
//! The layouter turns the pure spans from [`highlight`] into a `LayoutJob`.
//! Read-only mode keeps the widget selectable and copyable but rejects edits
//! by reverting the buffer after the widget runs; edit mode accepts changes
//! and the app layer feeds them into undo history.

use std::ops::Range;

use eframe::egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{Color32, FontId, TextEdit, Ui};
use zeroize::Zeroize as _;

use crate::ui::highlight::{self, Span};
use crate::ui::theme::Palette;

/// What happened in the editor this frame.
#[derive(Debug, Default)]
pub struct EditorOutput {
    /// The text changed (in edit mode).
    pub changed: bool,
    /// The widget currently has keyboard focus.
    pub focused: bool,
}

/// Style inputs for one frame of the editor.
pub struct EditorStyle<'a> {
    /// The palette for the current mode.
    pub palette: Palette,
    /// The mono font to use.
    pub font_id: &'a FontId,
    /// Search needle for match highlighting; empty for none.
    pub search: &'a str,
    /// Byte range of the current search hit, painted differently from the
    /// other matches.
    pub current_match: Option<Range<usize>>,
    /// Byte range to select in the editor this frame, moving the cursor there.
    pub select: Option<Range<usize>>,
    /// Whether the editor accepts edits.
    pub editing: bool,
}

/// Draw the editor over `text`, mutating it in place.
///
/// `original` is the text before this widget ran, used to roll back any
/// change when `editing` is false.
pub fn show(
    ui: &mut Ui,
    id_salt: &str,
    text: &mut String,
    original: &str,
    style: &EditorStyle<'_>,
) -> EditorOutput {
    let keywords = highlight::keyword_spans(text);
    let matches = highlight::find_spans(text, style.search);
    let spans = highlight::merge_spans(&keywords, &matches);
    let current = style.current_match.clone();
    let id = ui.make_persistent_id(id_salt);

    if let Some(range) = &style.select
        && let Some(range) = range_to_chars(text, range)
    {
        // Select the hit before the widget runs: a changed selection scrolls
        // the editor to the cursor, which repositions the visible caret.
        let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(range.start),
            CCursor::new(range.end),
        )));
        state.store(ui.ctx(), id);
    }

    let font_id = style.font_id.clone();
    let palette = style.palette;
    let mut layouter = |ui: &Ui, buffer: &dyn eframe::egui::TextBuffer, wrap_width: f32| {
        let job = build_job(
            buffer.as_str(),
            &spans,
            palette,
            &font_id,
            wrap_width,
            current.as_ref(),
        );
        ui.painter().layout_job(job)
    };

    let output = TextEdit::multiline(text)
        .id_salt(id_salt)
        .font(style.font_id.clone())
        .code_editor()
        .lock_focus(true)
        .desired_width(f32::INFINITY)
        .min_size(ui.available_size())
        .layouter(&mut layouter)
        .show(ui);

    if let Some(range) = &style.select
        && let Some(range) = range_to_chars(text, range)
    {
        // Scroll the hit into view even when the editor does not have keyboard
        // focus (e.g. when it was picked from the Find field or a toolbar
        // button): egui only auto-scrolls a focused text edit.
        let rect = output.galley.pos_from_cursor(CCursor::new(range.start));
        let rect = rect.translate(output.galley_pos.to_vec2());
        ui.scroll_to_rect(rect, None);
    }

    let mut changed = output.response.changed();
    let focused = output.response.has_focus();
    if changed && !style.editing {
        // Read-only mode: the widget is interactive so text can be selected
        // and copied, but any mutation is discarded.
        text.zeroize();
        text.push_str(original);
        changed = false;
    }
    EditorOutput { changed, focused }
}

/// Map a byte range in `text` to a char-index range, clamped to the text.
///
/// Ranges that do not lie on char boundaries are widened to the enclosing
/// chars; an out-of-range or inverted range selects nothing.
fn range_to_chars(text: &str, range: &Range<usize>) -> Option<Range<usize>> {
    if range.start > range.end || range.end > text.len() {
        return None;
    }
    let start = text
        .get(..range.start)
        .map(|prefix| prefix.chars().count())?;
    let end = text.get(..range.end).map(|prefix| prefix.chars().count())?;
    Some(start..end)
}

/// Build a highlighted layout job for `text` given precomputed spans.
///
/// `spans` must be sorted, non-overlapping, and within `text`; this is
/// guaranteed by [`highlight::merge_spans`].
#[must_use]
pub fn build_job(
    text: &str,
    spans: &[Span],
    palette: Palette,
    font_id: &FontId,
    wrap_width: f32,
    current_match: Option<&Range<usize>>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    let normal = TextFormat::simple(font_id.clone(), palette.text);
    let keyword_color = palette.keyword;
    let keyword = TextFormat {
        color: keyword_color,
        ..normal.clone()
    };
    let match_format = TextFormat {
        background: palette.match_bg,
        color: Color32::WHITE,
        ..normal.clone()
    };
    let current_format = TextFormat {
        background: palette.match_current_bg,
        color: Color32::WHITE,
        ..normal.clone()
    };

    let mut cursor = 0;
    for span in spans {
        if span.start < cursor || span.end > text.len() {
            continue;
        }
        if span.start > cursor
            && let Some(plain) = text.get(cursor..span.start)
        {
            job.append(plain, 0.0, normal.clone());
        }
        if let Some(part) = text.get(span.start..span.end) {
            let is_current = span.kind == highlight::SpanKind::Match
                && current_match
                    .is_some_and(|range| range.start == span.start && range.end == span.end);
            let format = if is_current {
                current_format.clone()
            } else {
                match span.kind {
                    highlight::SpanKind::Keyword => keyword.clone(),
                    highlight::SpanKind::Match => match_format.clone(),
                }
            };
            job.append(part, 0.0, format);
        }
        cursor = span.end;
    }
    if let Some(tail) = text.get(cursor..) {
        job.append(tail, 0.0, normal);
    }
    job
}

#[cfg(test)]
#[path = "editor/tests.rs"]
mod tests;

#[cfg(test)]
mod job_tests {
    use super::*;

    #[test]
    fn job_sections_cover_the_whole_text() {
        let text = "user: alice\npassword: secret";
        let spans = highlight::keyword_spans(text);
        let font = FontId::monospace(13.0);
        let job = build_job(text, &spans, Palette::for_mode(false), &font, 300.0, None);
        let mut covered = 0;
        for section in &job.sections {
            let range = (section.byte_range.start.0)..(section.byte_range.end.0);
            assert_eq!(range.start, covered, "contiguous");
            covered = range.end;
        }
        assert_eq!(covered, text.len());
    }
}
