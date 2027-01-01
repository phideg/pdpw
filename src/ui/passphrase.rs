//! The passphrase prompt: a modal window that asks for the store passphrase.
//!
//! The widget only edits the prompt state; the app layer consumes the
//! result (submitted passphrase or cancel) and performs the crypto.

use eframe::egui::{Align2, Context, Id, Order, TextEdit, Window};
use zeroize::Zeroize as _;

/// What the user did with the passphrase prompt this frame.
#[derive(Debug, PartialEq, Eq)]
pub enum PromptAction {
    /// Still waiting for input.
    None,
    /// The user submitted this passphrase.
    Submit(String),
    /// The user cancelled the prompt.
    Cancel,
}

/// Mutable state of the passphrase prompt.
#[derive(Debug, Default)]
pub struct PassphrasePrompt {
    /// The typed passphrase.
    pub input: String,
    /// An error shown under the field, e.g. a wrong passphrase.
    pub error: Option<String>,
    /// Whether the prompt is visible.
    pub visible: bool,
    /// Whether the input is revealed as plain text.
    pub reveal: bool,
    /// True until the field has been given focus after opening.
    first_frame: bool,
}

impl PassphrasePrompt {
    /// Show the prompt; returns what the user did.
    pub fn show(&mut self, ctx: &Context, title: &str) -> PromptAction {
        if !self.visible {
            return PromptAction::None;
        }
        let mut action = PromptAction::None;
        let mut open = true;
        Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .order(Order::Foreground)
            .id(Id::unique("pdpw-passphrase"))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label("Passphrase:");
                let field = TextEdit::singleline(&mut self.input)
                    .password(!self.reveal)
                    .desired_width(260.0);
                let response = ui.add(field);
                if self.first_frame {
                    self.first_frame = false;
                    // A widget that was focused when it disappeared (e.g. the
                    // `Create` button of the confirmation dialog) stays the
                    // focused id; take the focus explicitly instead of letting
                    // a stale focus linger.
                    ui.memory_mut(|mem| mem.request_focus(response.id));
                }
                // See the change-passphrase dialog: `lost_focus` persists for
                // two frames, so also require that this field held focus when
                // the frame began.
                let was_focused = ui.memory(|mem| mem.had_focus_last_frame(response.id));
                let submitted = response.lost_focus()
                    && was_focused
                    && ui.input(|i| i.key_pressed(eframe::egui::Key::Enter));
                if submitted {
                    action = PromptAction::Submit(std::mem::take(&mut self.input));
                }
                ui.checkbox(&mut self.reveal, "Show");
                if let Some(error) = &self.error {
                    ui.colored_label(eframe::egui::Color32::from_rgb(0xFF, 0x80, 0x80), error);
                }
                ui.horizontal(|ui| {
                    if ui.button("Unlock").clicked() {
                        action = PromptAction::Submit(std::mem::take(&mut self.input));
                    }
                    if ui.button("Cancel").clicked() {
                        action = PromptAction::Cancel;
                    }
                });
            });
        if !open && action == PromptAction::None {
            action = PromptAction::Cancel;
        }
        action
    }

    /// Open the prompt, clearing any previous input and error.
    pub fn open(&mut self) {
        self.visible = true;
        self.first_frame = true;
        self.error = None;
        self.input.zeroize();
    }

    /// Close the prompt.
    pub fn close(&mut self) {
        self.visible = false;
        self.input.zeroize();
    }
}

/// What the user did with the change-passphrase dialog this frame.
#[derive(Debug, PartialEq, Eq)]
pub enum ChangeAction {
    /// Still waiting for input.
    None,
    /// The user submitted the old and new passphrases.
    Submit { old: String, new: String },
    /// The user cancelled the dialog.
    Cancel,
}

/// Mutable state of the change-passphrase dialog.
#[derive(Debug, Default)]
pub struct ChangePassphraseDialog {
    /// The current passphrase, typed by the user.
    pub old: String,
    /// The passphrase to set.
    pub new: String,
    /// The new passphrase typed a second time.
    pub confirm: String,
    /// An error shown in the dialog, e.g. wrong old passphrase.
    pub error: Option<String>,
    /// Whether the dialog is visible.
    pub visible: bool,
    /// Whether the fields are revealed as plain text.
    pub reveal: bool,
    /// True until the first field has been given focus after opening.
    first_frame: bool,
}

impl ChangePassphraseDialog {
    /// Open the dialog, clearing any previous input and error.
    pub fn open(&mut self) {
        self.visible = true;
        self.first_frame = true;
        self.error = None;
        self.old.zeroize();
        self.new.zeroize();
        self.confirm.zeroize();
    }

    /// Close the dialog.
    pub fn close(&mut self) {
        self.visible = false;
        self.old.zeroize();
        self.new.zeroize();
        self.confirm.zeroize();
    }

    /// Show the dialog; returns what the user did.
    pub fn show(&mut self, ctx: &Context) -> ChangeAction {
        if !self.visible {
            return ChangeAction::None;
        }
        let mut action = ChangeAction::None;
        let mut open = true;
        Window::new("Change passphrase")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .order(Order::Foreground)
            .id(Id::unique("pdpw-change-passphrase"))
            .open(&mut open)
            .show(ctx, |ui| {
                let mut enter_pressed = false;
                ui.label("Current passphrase:");
                let old = ui.add(
                    TextEdit::singleline(&mut self.old)
                        .password(!self.reveal)
                        .desired_width(260.0),
                );
                if self.first_frame {
                    self.first_frame = false;
                    ui.memory_mut(|mem| mem.request_focus(old.id));
                }
                ui.label("New passphrase:");
                let new = ui.add(
                    TextEdit::singleline(&mut self.new)
                        .password(!self.reveal)
                        .desired_width(260.0),
                );
                ui.label("Repeat new passphrase:");
                let confirm = ui.add(
                    TextEdit::singleline(&mut self.confirm)
                        .password(!self.reveal)
                        .desired_width(260.0),
                );
                // Enter submits only when the Enter key event lands in the
                // same frame on the field that held focus when the frame
                // began: a single-line field surrenders focus on Enter and
                // `lost_focus` stays true for two frames, so an unguarded
                // check re-submits the already consumed fields on the next
                // Enter press and reports a bogus mismatch.
                if ui.input(|i| i.key_pressed(eframe::egui::Key::Enter)) {
                    for response in [old, new, confirm] {
                        let was_focused = ui.memory(|mem| mem.had_focus_last_frame(response.id));
                        if response.lost_focus() && was_focused {
                            enter_pressed = true;
                        }
                    }
                }
                ui.checkbox(&mut self.reveal, "Show");
                if let Some(error) = &self.error {
                    ui.colored_label(eframe::egui::Color32::from_rgb(0xFF, 0x80, 0x80), error);
                }
                let mut clicked_submit = false;
                ui.horizontal(|ui| {
                    if ui.button("Change").clicked() {
                        clicked_submit = true;
                    }
                    if ui.button("Cancel").clicked() {
                        action = ChangeAction::Cancel;
                    }
                });
                if enter_pressed || clicked_submit {
                    if self.new != self.confirm {
                        self.error = Some("the new passphrases do not match".to_owned());
                    } else if self.new.is_empty() {
                        self.error = Some("the new passphrase must not be empty".to_owned());
                    } else {
                        action = ChangeAction::Submit {
                            old: std::mem::take(&mut self.old),
                            new: std::mem::take(&mut self.new),
                        };
                        self.confirm.zeroize();
                    }
                }
            });
        if !open && action == ChangeAction::None {
            action = ChangeAction::Cancel;
        }
        action
    }
}

/// What the user did with the create-store confirmation this frame.
#[derive(Debug, PartialEq, Eq)]
pub enum CreateAction {
    /// Still waiting for input.
    None,
    /// The user agreed to create a new store file.
    Create,
    /// The user declined (or closed the window); nothing is created.
    Cancel,
}

/// The dialog that asks before a missing store file is created.
///
/// `Create` is preselected: it has keyboard focus when the dialog opens, so
/// `Enter` confirms it. `Tab`/arrow keys move the focus to `Cancel`; if the
/// focus leaves both buttons (e.g. a click on the backdrop) it returns to
/// `Create`.
#[derive(Debug, Default)]
pub struct CreateConfirmDialog {
    /// Whether the dialog is visible.
    pub visible: bool,
    /// The id of the `Create` button, known after the dialog is laid out.
    create_id: Option<Id>,
    /// The id of the `Cancel` button.
    cancel_id: Option<Id>,
}

impl CreateConfirmDialog {
    /// Open the dialog; `Create` is selected once the dialog is laid out.
    pub fn open(&mut self) {
        self.visible = true;
    }

    /// Close the dialog. The next `show` does nothing and requests no focus.
    pub fn close(&mut self) {
        self.visible = false;
    }

    /// Whether `id` is one of the dialog's buttons, for tests.
    #[cfg(test)]
    pub(crate) fn is_button(&self, id: Id, _ctx: &Context) -> bool {
        Some(id) == self.create_id || Some(id) == self.cancel_id
    }

    /// Whether the `Create` button holds the keyboard focus, for tests.
    #[cfg(test)]
    pub(crate) fn create_is_focused(&self, ctx: &Context) -> bool {
        self.create_id
            .is_some_and(|id| ctx.memory(|mem| mem.has_focus(id)))
    }

    /// The `Create` button id, for tests.
    #[cfg(test)]
    pub(crate) fn create_id(&self) -> Option<Id> {
        self.create_id
    }

    /// Keep the keyboard focus on `Create` (pre-selected) until the user moves
    /// it to `Cancel`.
    ///
    /// Called after the window is drawn: the window's own widgets (title bar,
    /// close button) are created after the body and would otherwise take the
    /// focus on the frame they are clicked.
    fn keep_focus(&mut self, ctx: &Context) {
        let Some(create) = self.create_id else {
            // Not laid out yet: draw the window on the next frame so the
            // buttons get their ids and `Create` can be selected.
            ctx.request_repaint();
            return;
        };
        // Focus the preselected `Create` unless the user moved it to `Cancel`
        // (Tab/arrows). `on_buttons` is false when focus is nowhere (e.g. the
        // dialog was just opened or a click landed on the backdrop).
        let on_buttons = ctx.memory(|mem| {
            mem.has_focus(create) || self.cancel_id.is_some_and(|id| mem.has_focus(id))
        });
        if !on_buttons {
            ctx.memory_mut(|mem| mem.request_focus(create));
        }
    }

    /// Show the dialog asking whether `path` should be created; returns what
    /// the user did.
    pub fn show(&mut self, ctx: &Context, path: &str) -> CreateAction {
        if !self.visible {
            return CreateAction::None;
        }
        let mut action = CreateAction::None;
        let mut open = true;
        Window::new("Create new store?")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .order(Order::Foreground)
            .id(Id::unique("pdpw-create-confirm"))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!("The store file {path} does not exist."));
                ui.label("Create a new empty store file?");
                ui.horizontal(|ui| {
                    let create = ui.button("Create");
                    self.create_id = Some(create.id);
                    if create.clicked() {
                        action = CreateAction::Create;
                    }
                    let cancel = ui.button("Cancel");
                    self.cancel_id = Some(cancel.id);
                    if cancel.clicked() {
                        action = CreateAction::Cancel;
                    }
                });
            });
        if action != CreateAction::None {
            // The dialog is going away this frame: leave the focus alone and
            // do not touch it again after closing, so the closed dialog can
            // never steal the focus of the passphrase prompt.
            self.close();
            return action;
        }
        self.keep_focus(ctx);
        if !open {
            self.close();
            return CreateAction::Cancel;
        }
        action
    }
}

#[cfg(test)]
mod tests;
