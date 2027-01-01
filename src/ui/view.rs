//! The top-level egui view: toolbar, editor, status bar, passphrase prompt,
//! and keyboard shortcuts. It only turns input into [`AppCommand`]s and draws
//! [`AppState`]; all state transitions happen in `app`.

use eframe::egui::{self, CentralPanel, Context, FontId, Frame, Key, Panel, ScrollArea};
use zeroize::Zeroizing;

use crate::app::{AppCommand, AppState, Phase};
use crate::storage::SharedPathLock;
use crate::ui::about::{AboutAction, AboutDialog};
use crate::ui::editor::{self, EditorStyle};
use crate::ui::passphrase::{
    ChangeAction, ChangePassphraseDialog, CreateAction, CreateConfirmDialog, PassphrasePrompt,
    PromptAction,
};
use crate::ui::theme::{self, Palette};

#[cfg(test)]
#[path = "view/tests.rs"]
mod tests;

#[derive(Default, PartialEq, Eq)]
enum QuitState {
    #[default]
    Idle,
    Confirming,
    Approved,
}

/// The egui-facing part of the app: the prompt widget and view state.
#[derive(Default)]
pub struct View {
    prompt: PassphrasePrompt,
    create: CreateConfirmDialog,
    change: ChangePassphraseDialog,
    about: AboutDialog,
    last_editing: bool,
    quit_state: QuitState,
    /// The title last sent to the viewport, so it is only sent on change.
    last_title: Option<String>,
    /// The persistent id of the editor widget, where its cursor state lives,
    /// and that of the scroll area around it.
    #[cfg(test)]
    editor_id: Option<egui::Id>,
    #[cfg(test)]
    scroll_id: Option<egui::Id>,
    /// The id of the Find field, remembered from the last frame so
    /// `Ctrl+F` can move focus into it.
    find_id: Option<egui::Id>,
    /// Set by `Ctrl+F`, consumed when the toolbar is drawn this frame.
    focus_find: bool,
}

impl View {
    /// The window title: the crate name and version.
    #[must_use]
    pub fn window_title() -> String {
        format!("pdpw {}", env!("CARGO_PKG_VERSION"))
    }

    /// Intercept native close requests, including when no UI frame is drawn.
    pub fn handle_close_request(&mut self, ctx: &Context, state: &mut AppState) {
        if ctx.input(|input| input.viewport().close_requested())
            && state.is_dirty()
            && self.quit_state != QuitState::Approved
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            state.quit = true;
            ctx.request_repaint();
        }
    }

    /// Draw one frame inside the root `ui`.
    pub fn show(&mut self, root: &mut egui::Ui, state: &mut AppState, lock: &SharedPathLock) {
        let ctx = root.ctx().clone();
        // egui otherwise emits Close for Cmd+Q at the end of the frame,
        // bypassing both our confirmation and dialog shortcut suppression.
        ctx.options_mut(|options| options.quit_shortcuts.clear());
        if self.last_title.as_deref() != Some(Self::window_title().as_str()) {
            let title = Self::window_title();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = Some(title);
        }
        self.handle_close_request(&ctx, state);
        self.handle_shortcuts(&ctx, state);
        if self.quit_state == QuitState::Confirming || self.about.visible || self.change.visible {
            root.disable();
        }

        // Poll before matching so an unlocking phase that just finished is
        // drawn as its new phase in this frame.
        state.poll_unlock();
        if !matches!(state.phase, Phase::Open(_)) && self.change.visible {
            self.change.close();
        }
        match state.phase {
            Phase::PassphrasePrompt => self.show_prompt(root, &ctx, state, lock),
            Phase::Unlocking(_) => {
                if self.prompt.visible {
                    self.prompt.close();
                }
                Self::show_unlocking(root, &ctx, state);
            }
            Phase::Open(_) => {
                if self.prompt.visible {
                    self.prompt.close();
                }
                self.show_editor(root, &ctx, state);
            }
        }

        // Draw an existing confirmation before accepting new quit requests so
        // the Escape that requested quit cannot also dismiss the dialog.
        if self.quit_state == QuitState::Confirming {
            self.show_quit_confirmation(&ctx, state);
        }
        if state.quit && self.quit_state != QuitState::Approved {
            if state.is_dirty() {
                state.quit = false;
                self.quit_state = QuitState::Confirming;
                ctx.request_repaint();
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn show_quit_confirmation(&mut self, ctx: &Context, state: &mut AppState) {
        let mut discard = false;
        let mut save = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::unique("pdpw-confirm-quit")).show(ctx, |ui| {
            ui.heading("Discard unsaved changes?");
            ui.label("Save your changes before quitting, or discard them.");
            if let Some(status) = &state.status {
                ui.label(status);
            }
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
                if ui.button("Save and quit").clicked() {
                    save = true;
                }
                if ui.button("Discard and quit").clicked() {
                    discard = true;
                }
            });
        });
        if ctx.input(|input| input.key_pressed(Key::Escape)) {
            cancel = true;
        }
        if save {
            state.apply(AppCommand::Save);
            if !state.is_dirty() {
                discard = true;
            }
        }
        if cancel {
            self.quit_state = QuitState::Idle;
            state.quit = false;
        } else if discard {
            self.quit_state = QuitState::Approved;
            state.quit = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Progress screen shown while the store is being decrypted.
    fn show_unlocking(root: &mut egui::Ui, ctx: &Context, state: &AppState) {
        CentralPanel::default().show(root, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.heading(format!("Unlock {}", state.path));
                ui.add_space(24.0);
                ui.add(egui::Spinner::new().size(32.0));
                ui.add_space(8.0);
                ui.label(&state.unlocking_label);
            });
        });
        // Poll the worker thread about once per frame.
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }

    /// The heading panel drawn behind the pre-unlock dialogs.
    fn draw_prompt_backdrop(root: &mut egui::Ui, state: &AppState) {
        CentralPanel::default().show(root, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.heading(format!("Unlock {}", state.path));
                ui.add_space(12.0);
            });
        });
    }

    fn show_prompt(
        &mut self,
        root: &mut egui::Ui,
        ctx: &Context,
        state: &mut AppState,
        lock: &SharedPathLock,
    ) {
        // Ask before a missing store file is created: the passphrase prompt
        // only opens once the user agreed to create the file. `needs_create`
        // turns false as soon as `create_confirmed` is set, so consent leads
        // straight into the passphrase prompt in the same frame.
        if state.needs_create() {
            if !self.create.visible {
                self.create.open();
            }
            Self::draw_prompt_backdrop(root, state);
            let shown = state.display_path();
            match self.create.show(ctx, &shown) {
                CreateAction::Create => {
                    self.create.close();
                    state.create_confirmed = true;
                }
                CreateAction::Cancel => {
                    self.create.close();
                    state.quit = true;
                    return;
                }
                CreateAction::None => {
                    ctx.request_repaint();
                    return;
                }
            }
        } else if self.create.visible {
            self.create.close();
        }
        if !self.prompt.visible {
            self.prompt.open();
        }
        self.prompt.error.clone_from(&state.prompt_error);
        Self::draw_prompt_backdrop(root, state);
        let title = format!("Unlock {}", state.path);
        match self.prompt.show(ctx, &title) {
            PromptAction::Submit(passphrase) => {
                self.prompt.close();
                state.prompt_error = None;
                state.unlock(passphrase, lock);
                if !state.is_unlocking() && !state.is_open() {
                    // The worker thread could not be started.
                    self.prompt.open();
                }
            }
            PromptAction::Cancel => state.quit = true,
            PromptAction::None => {}
        }
        self.show_about(ctx);
        // Keep the focused text field responsive while the prompt is open.
        ctx.request_repaint();
    }

    /// The top toolbar: mode, save, passphrase, undo/redo, and find.
    fn show_toolbar(&mut self, root: &mut egui::Ui, state: &mut AppState, editing: bool) {
        Panel::top("pdpw-toolbar").show(root, |ui| {
            ui.horizontal(|ui| {
                let label = if editing {
                    "Switch to read-only (Esc)"
                } else {
                    "Edit (Ctrl+E)"
                };
                if ui.button(label).clicked() {
                    state.apply(AppCommand::ToggleEdit);
                }
                if editing && ui.button("Save (Ctrl+S)").clicked() {
                    state.apply(AppCommand::Save);
                }
                if editing {
                    let dirty = state.is_dirty();
                    let button = ui
                        .add_enabled(!dirty, egui::Button::new("Change passphrase…"))
                        .on_disabled_hover_text("Save your changes first");
                    if button.clicked() {
                        self.change.open();
                    }
                }
                ui.separator();
                if editing && ui.button("Undo").clicked() {
                    state.apply(AppCommand::Undo);
                }
                if editing && ui.button("Redo").clicked() {
                    state.apply(AppCommand::Redo);
                }
                ui.separator();
                ui.label("Find:");
                let find = ui.add(
                    egui::TextEdit::singleline(&mut state.search)
                        .id_salt("pdpw-find")
                        .hint_text("search text")
                        .desired_width(180.0),
                );
                self.find_id = Some(find.id);
                if self.focus_find {
                    find.request_focus();
                    self.focus_find = false;
                }
                if find.changed() {
                    state.set_search_changed();
                }
                // Plain Enter surrenders the field's focus (egui's default
                // return key), Shift+Enter keeps it. `lost_focus` stays true
                // for two frames, so gate on the frame-local key press.
                let stepped = ui.input(|i| {
                    i.key_pressed(Key::Enter).then_some({
                        if i.modifiers.shift {
                            AppCommand::SearchPrev
                        } else {
                            AppCommand::SearchNext
                        }
                    })
                });
                if let Some(command) = stepped
                    && ui.is_enabled()
                    && (find.lost_focus() || find.has_focus())
                {
                    state.apply(command);
                }
                if ui.button("Prev").clicked() {
                    state.apply(AppCommand::SearchPrev);
                }
                if ui.button("Next").clicked() {
                    state.apply(AppCommand::SearchNext);
                }
                if let Some((current, total)) = state.search_progress() {
                    ui.weak(format!("{current}/{total}"));
                }
            });
        });
    }

    /// Editor mode, toolbar, and status bar.
    fn show_editor(&mut self, root: &mut egui::Ui, ctx: &Context, state: &mut AppState) {
        let editing = state.mode.is_editing();
        if editing != self.last_editing {
            theme::apply(ctx, editing);
            self.last_editing = editing;
        }
        let palette = Palette::for_mode(editing);

        self.show_toolbar(root, state, editing);

        Panel::bottom("pdpw-status").show(root, |ui| {
            ui.horizontal(|ui| {
                if editing {
                    ui.colored_label(theme::accent(), theme::mode_label(true));
                } else {
                    ui.weak(theme::mode_label(false));
                }
                if state.is_dirty() {
                    ui.separator();
                    ui.colored_label(theme::accent(), "UNSAVED CHANGES");
                }
                if let Some(status) = &state.status {
                    ui.separator();
                    ui.label(status);
                } else if state.is_open() {
                    ui.separator();
                    ui.label("opened");
                    let full_path = state.display_path();
                    ui.weak(full_path).on_hover_text("store file");
                } else {
                    ui.separator();
                    let full_path = state.display_path();
                    ui.weak(full_path).on_hover_text("store file");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("About")
                        .on_hover_text("About pdpw (F1)")
                        .clicked()
                    {
                        self.about.open();
                    }
                });
            });
        });

        CentralPanel::default().show(root, |ui| {
            let frame = Frame::new()
                .fill(palette.bg)
                .stroke(theme::editor_border(editing))
                .inner_margin(10.0);
            frame.show(ui, |ui| {
                let search = state.search.clone();
                let current_match = state.current_hit();
                let select = state.take_search_select();
                let Some(doc) = state.document_mut() else {
                    return;
                };
                let font_id = FontId::monospace(13.0);
                let style = EditorStyle {
                    palette,
                    font_id: &font_id,
                    search: &search,
                    current_match,
                    select,
                    editing,
                };
                let original = Zeroizing::new(doc.text().to_owned());
                let mut text = Zeroizing::new(original.to_string());
                // The editor fills the panel; scrollbars appear once the text
                // outgrows the visible area.
                let scroll = ScrollArea::both().auto_shrink([false, false]);
                let scrolled = scroll.show(ui, |ui| {
                    #[cfg(test)]
                    {
                        self.editor_id = Some(ui.make_persistent_id("pdpw-editor"));
                    }
                    editor::show(ui, "pdpw-editor", &mut text, &original, &style)
                });
                #[cfg(test)]
                {
                    self.scroll_id = Some(scrolled.id);
                }
                let output = scrolled.inner;
                if output.changed {
                    doc.sync_from_editor(std::mem::take(&mut *text), doc.cursor());
                    doc.record();
                }
            });
        });

        if self.quit_state != QuitState::Confirming {
            if editing && !state.is_dirty() {
                self.show_change_dialog(ctx, state);
            } else if self.change.visible {
                self.change.close();
            }
            self.show_about(ctx);
        }
    }

    /// The about screen, drawn above everything else.
    fn show_about(&mut self, ctx: &Context) {
        if self.about.show(ctx) == AboutAction::Close {
            self.about.close();
        }
    }

    /// Change-passphrase dialog, opened from the edit-mode toolbar.
    fn show_change_dialog(&mut self, ctx: &Context, state: &mut AppState) {
        match self.change.show(ctx) {
            ChangeAction::Submit { old, new } => {
                let old = Zeroizing::new(old);
                let new = Zeroizing::new(new);
                match state.change_passphrase(&old, &new) {
                    Ok(()) => self.change.close(),
                    Err(err) => self.change.error = Some(err),
                }
            }
            ChangeAction::Cancel => self.change.close(),
            ChangeAction::None => {}
        }
    }

    /// Keyboard shortcuts, converted to commands.
    fn handle_shortcuts(&mut self, ctx: &Context, state: &mut AppState) {
        if self.quit_state == QuitState::Confirming
            || self.prompt.visible
            || self.create.visible
            || self.change.visible
            || self.about.visible
            || state.quit
        {
            return;
        }
        let mut commands = Vec::new();
        ctx.input(|input| {
            let cmd = input.modifiers.command;
            if cmd && input.key_pressed(Key::F) && state.is_open() && !self.prompt.visible {
                self.focus_find = true;
            }
            if input.key_pressed(Key::Escape) && state.is_open() && !self.prompt.visible {
                commands.push(if state.mode.is_editing() {
                    AppCommand::ToggleEdit
                } else {
                    AppCommand::Quit
                });
            }
            if cmd && input.key_pressed(Key::E) {
                commands.push(AppCommand::ToggleEdit);
            }
            if cmd && input.key_pressed(Key::S) && state.mode.is_editing() {
                commands.push(AppCommand::Save);
            }
            if cmd && input.key_pressed(Key::Z) {
                commands.push(if input.modifiers.shift {
                    AppCommand::Redo
                } else {
                    AppCommand::Undo
                });
            }
            if cmd && input.key_pressed(Key::Y) {
                commands.push(AppCommand::Redo);
            }
            if cmd && input.key_pressed(Key::Q) {
                commands.push(AppCommand::Quit);
            }
            if input.key_pressed(Key::F1) {
                self.about.open();
            }
        });
        for command in commands {
            state.apply(command);
        }
    }
}
