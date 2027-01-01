//! Visual theme: read-only vs edit mode, plus keyword and match colours.
//!
//! Edit mode changes the look and feel unmistakably: the editor gets a tinted
//! background, an accent border, and a status bar that says "EDITING".

use eframe::egui::{Color32, Stroke, Visuals};

/// Colours for the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// Normal text colour.
    pub text: Color32,
    /// Keyword text colour.
    pub keyword: Color32,
    /// Keyword text colour in edit mode (brighter, to signal editing).
    pub keyword_edit: Color32,
    /// Search match background.
    pub match_bg: Color32,
    /// Background of the current (stepped-to) search match.
    pub match_current_bg: Color32,
    /// Background of the editor panel.
    pub bg: Color32,
    /// Whether the editor is in edit mode.
    pub editing: bool,
}

impl Palette {
    /// The palette for the given mode.
    #[must_use]
    pub fn for_mode(editing: bool) -> Self {
        if editing {
            Self {
                text: Color32::from_rgb(0xEC, 0xF2, 0xFF),
                keyword: Color32::from_rgb(0xFF, 0xC8, 0x6B),
                keyword_edit: Color32::from_rgb(0xFF, 0xE0, 0x8A),
                match_bg: Color32::from_rgb(0x5A, 0x45, 0x00),
                match_current_bg: Color32::from_rgb(0xB0, 0x6A, 0x00),
                bg: Color32::from_rgb(0x1E, 0x22, 0x30),
                editing: true,
            }
        } else {
            Self {
                text: Color32::from_rgb(0xC8, 0xD0, 0xDC),
                keyword: Color32::from_rgb(0x9F, 0xBF, 0xE0),
                keyword_edit: Color32::from_rgb(0x9F, 0xBF, 0xE0),
                match_bg: Color32::from_rgb(0x33, 0x3B, 0x66),
                match_current_bg: Color32::from_rgb(0x4A, 0x60, 0xB0),
                bg: Color32::from_rgb(0x15, 0x16, 0x1A),
                editing: false,
            }
        }
    }
}

/// Apply the mode's overall egui visuals to `ctx`.
pub fn apply(ctx: &eframe::egui::Context, editing: bool) {
    let mut visuals = Visuals::dark();
    if editing {
        visuals.panel_fill = Palette::for_mode(true).bg;
        visuals.selection.bg_fill = Color32::from_rgb(0x2E, 0x4A, 0x7A);
        visuals.window_stroke = Stroke::new(1.0, Color32::from_rgb(0xFF, 0xC8, 0x6B));
    } else {
        visuals.panel_fill = Palette::for_mode(false).bg;
        visuals.selection.bg_fill = Color32::from_rgb(0x35, 0x3B, 0x4A);
    }
    ctx.set_visuals(visuals);
}

/// The edit-mode accent colour.
#[must_use]
pub const fn accent() -> Color32 {
    Color32::from_rgb(0xFF, 0xC8, 0x6B)
}

/// The border stroke around the editor: an accent border in edit mode.
#[must_use]
pub fn editor_border(editing: bool) -> Stroke {
    if editing {
        Stroke::new(2.0, accent())
    } else {
        Stroke::new(1.0, Color32::from_rgb(0x2A, 0x2E, 0x3A))
    }
}

/// The status-bar label for the current mode.
#[must_use]
pub fn mode_label(editing: bool) -> &'static str {
    if editing { "EDITING" } else { "READ-ONLY" }
}
