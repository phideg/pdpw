//! The about screen: version, authors, the build's git commit, the Rust
//! compiler, and the versions of the direct dependencies.
//!
//! The build stamps come from `build.rs` through `OUT_DIR/build_info.rs`.

use eframe::egui::load::SizedTexture;
use eframe::egui::{Align2, Context, Grid, Id, Key, Order, ScrollArea, Window};

const ICON: &[u8] = include_bytes!("../../assets/pdpw_icon.rgba");

fn icon(ctx: &Context) -> eframe::egui::TextureHandle {
    let image = eframe::egui::ColorImage::from_rgba_unmultiplied([64, 64], ICON);
    ctx.load_texture("pdpw-icon", image, eframe::egui::TextureOptions::LINEAR)
}

/// Build information recorded at compile time by `build.rs`.
mod build_info {
    include!(concat!(env!("OUT_DIR"), "/build_info.rs"));
}

/// The crate version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The authors from `Cargo.toml`.
pub const AUTHORS: &str = env!("CARGO_PKG_AUTHORS");
/// The short git hash of the build, with a `-dirty` suffix when the work tree
/// had uncommitted changes.
pub const GIT_HASH: &str = build_info::GIT_HASH;
/// The full git commit of the build.
pub const GIT_COMMIT: &str = build_info::GIT_COMMIT;
/// The commit date (`YYYY-MM-DD`) of the build.
pub const GIT_DATE: &str = build_info::GIT_DATE;
/// The `rustc --version` line of the compiler used for the build.
pub const RUSTC_VERSION: &str = build_info::RUSTC_VERSION;
/// The direct dependencies and their resolved versions.
pub const DEPENDENCIES: &[(&str, &str)] = build_info::DEPENDENCIES;

/// What the user did with the about screen this frame.
#[derive(Debug, PartialEq, Eq)]
pub enum AboutAction {
    /// Still open.
    None,
    /// The user closed it (button, Escape, or the window's close button).
    Close,
}

/// State of the about screen.
#[derive(Debug, Default)]
pub struct AboutDialog {
    /// Whether the screen is visible.
    pub visible: bool,
}

impl AboutDialog {
    /// Open the screen.
    pub fn open(&mut self) {
        self.visible = true;
    }

    /// Close the screen.
    pub fn close(&mut self) {
        self.visible = false;
    }

    /// One row of the details grid.
    fn row(ui: &mut eframe::egui::Ui, label: &str, value: &str) {
        ui.strong(label);
        ui.monospace(value);
        ui.end_row();
    }

    /// Show the screen; returns what the user did.
    pub fn show(&mut self, ctx: &Context) -> AboutAction {
        if !self.visible {
            return AboutAction::None;
        }
        let mut action = AboutAction::None;
        let mut open = true;
        Window::new("About pdpw")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .order(Order::Foreground)
            .id(Id::unique("pdpw-about"))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add(eframe::egui::Image::from_texture(SizedTexture::new(
                        icon(ctx).id(),
                        [48.0, 48.0],
                    )));
                    ui.heading(format!("pdpw {VERSION}"));
                });
                ui.add_space(8.0);
                Grid::new("pdpw-about-details")
                    .num_columns(2)
                    .spacing([16.0, 4.0])
                    .show(ui, |ui| {
                        Self::row(ui, "Version", VERSION);
                        Self::row(ui, "Authors", AUTHORS);
                        Self::row(ui, "Git commit", GIT_COMMIT);
                        Self::row(ui, "Git hash", GIT_HASH);
                        Self::row(ui, "Commit date", GIT_DATE);
                        Self::row(ui, "Rust", RUSTC_VERSION);
                    });
                ui.add_space(8.0);
                ui.strong(format!("Dependencies ({})", DEPENDENCIES.len()));
                ui.add_space(4.0);
                ScrollArea::vertical()
                    .id_salt("pdpw-about-deps-scroll")
                    .max_height(220.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        Grid::new("pdpw-about-deps")
                            .num_columns(2)
                            .spacing([16.0, 2.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for (name, version) in DEPENDENCIES {
                                    ui.monospace(*name);
                                    ui.monospace(*version);
                                    ui.end_row();
                                }
                            });
                    });
                ui.add_space(8.0);
                if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    action = AboutAction::Close;
                }
            });
        if action == AboutAction::Close || !open {
            self.close();
            return AboutAction::Close;
        }
        AboutAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every dependency in `Cargo.toml` is listed on the about screen, and
    /// every listed dependency is a real one.
    #[test]
    fn every_dependency_is_listed() {
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let text = std::fs::read_to_string(manifest).expect("read Cargo.toml");
        let mut declared = Vec::new();
        let mut in_dependencies = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_dependencies = line == "[dependencies]"
                    || (line.starts_with("[target.") && line.ends_with(".dependencies]"));
                continue;
            }
            if in_dependencies && let Some((name, _)) = line.split_once('=') {
                declared.push(name.trim().to_owned());
            }
        }
        declared.sort();
        declared.dedup();
        let listed: Vec<String> = DEPENDENCIES
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect();
        assert_eq!(
            listed, declared,
            "about screen dependencies match Cargo.toml"
        );
        for (name, version) in DEPENDENCIES {
            assert!(
                version.chars().next().is_some_and(|c| c.is_ascii_digit()),
                "{name} has a resolved version, got {version:?}"
            );
        }
    }

    #[test]
    fn build_stamps_are_present() {
        assert!(!VERSION.is_empty(), "version");
        assert!(!AUTHORS.is_empty(), "authors");
        assert!(!GIT_COMMIT.is_empty(), "git commit");
        assert!(!GIT_HASH.is_empty(), "git hash");
        assert!(!GIT_DATE.is_empty(), "commit date");
        assert!(
            RUSTC_VERSION.starts_with("rustc "),
            "rustc version: {RUSTC_VERSION}"
        );
    }
}
