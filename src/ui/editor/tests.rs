//! Frame-driven tests for the editor: a pending selection moves the cursor.

use eframe::egui::text_edit::TextEditState;
use eframe::egui::{Context, RawInput};

use super::*;

const ID_SALT: &str = "pdpw-editor";

/// Draw one editor frame; return the editor text and the cursor selection as
/// char indices after the frame.
fn frame(
    ctx: &Context,
    text: &str,
    select: Option<Range<usize>>,
) -> (String, Option<Range<usize>>) {
    let font = FontId::monospace(13.0);
    let style = EditorStyle {
        palette: Palette::for_mode(true),
        font_id: &font,
        search: "word",
        current_match: select.clone(),
        select,
        editing: true,
    };
    let mut buffer = text.to_owned();
    let original = text.to_owned();
    let mut id = None;
    let out = ctx.run_ui(RawInput::default(), |ui| {
        let _ = show(ui, ID_SALT, &mut buffer, &original, &style);
        id = Some(ui.make_persistent_id(ID_SALT));
    });
    out.drop_without_applying_deltas();
    let cursor = TextEditState::load(ctx, id.expect("ran one frame"))
        .and_then(|state| state.cursor.char_range())
        .map(|range| {
            let [start, end] = range.sorted_cursors();
            start.index.0..end.index.0
        });
    (buffer, cursor)
}

/// The selected range becomes the editor's cursor selection, so the found
/// word is selected and the caret sits on it.
#[test]
fn select_moves_the_cursor() {
    let ctx = Context::default();
    let text = "one word two word";
    let (buffer, cursor) = frame(&ctx, text, Some(13..17));
    assert_eq!(buffer, text);
    assert_eq!(cursor, Some(13..17));
}

/// A hit on a later line is converted to char indices correctly.
#[test]
fn select_moves_cursor_on_later_line() {
    let ctx = Context::default();
    let text = "alpha\nbeta\nword\ngamma\nword\n";
    let (_, cursor) = frame(&ctx, text, Some(13..17));
    assert_eq!(cursor, Some(13..17));
}

/// Non-ASCII text before the hit shifts the char index.
#[test]
fn select_converts_bytes_to_chars() {
    let ctx = Context::default();
    let text = "äöü word";
    // 'ä', 'ö', 'ü' are two bytes each: the hit starts at byte 7, char 4.
    let start = text.find("word").expect("hit");
    let (_, cursor) = frame(&ctx, text, Some(start..start + 4));
    assert_eq!(cursor, Some(4..8));
}

/// `range_to_chars` rejects ranges outside the text or not on char bounds.
#[test]
fn range_to_chars_is_checked() {
    let text = "ä word";
    assert_eq!(range_to_chars(text, &(0..1)), None);
    assert_eq!(range_to_chars(text, &(0..2)), Some(0..1));
    assert_eq!(range_to_chars(text, &(2..6)), Some(1..5));
    assert_eq!(range_to_chars(text, &(2..99)), None);
    assert_eq!(range_to_chars(text, &(6..6)), Some(5..5));
}
