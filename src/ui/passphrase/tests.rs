//! Frame-driven tests for the change-passphrase dialog.

use eframe::egui::{Context, Event, Key, Modifiers, RawInput};

use super::{ChangeAction, ChangePassphraseDialog};

fn frame(ctx: &Context, dialog: &mut ChangePassphraseDialog, events: Vec<Event>) -> ChangeAction {
    let input = RawInput {
        events,
        ..RawInput::default()
    };
    let mut action = ChangeAction::None;
    let out = ctx.run_ui(input, |ui| {
        action = dialog.show(ui.ctx());
    });
    out.drop_without_applying_deltas();
    action
}

fn enter() -> Vec<Event> {
    vec![
        Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
        Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn filled() -> ChangePassphraseDialog {
    let mut dialog = ChangePassphraseDialog::default();
    dialog.open();
    dialog.old = "old-pw".to_owned();
    dialog.new = "new-pw".to_owned();
    dialog.confirm = "new-pw".to_owned();
    dialog
}

/// Enter submits exactly once. `lost_focus` stays true for two frames, so a
/// second frame carrying Enter must not re-validate the already consumed
/// fields (which would report a bogus mismatch).
#[test]
fn enter_submits_once() {
    let ctx = Context::default();
    let mut dialog = filled();
    let _ = frame(&ctx, &mut dialog, Vec::new());

    assert_eq!(
        frame(&ctx, &mut dialog, enter()),
        ChangeAction::Submit {
            old: "old-pw".to_owned(),
            new: "new-pw".to_owned(),
        }
    );

    // Pressing Enter again while no field is focused must do nothing and
    // must not validate the empty fields.
    let again = frame(&ctx, &mut dialog, enter());
    assert_eq!(again, ChangeAction::None);
    assert_eq!(dialog.error, None);

    // The same across idle frames.
    let _ = frame(&ctx, &mut dialog, Vec::new());
    let again = frame(&ctx, &mut dialog, enter());
    assert_eq!(again, ChangeAction::None);
    assert_eq!(dialog.error, None);
}

/// The unlock prompt has the same two-frame `lost_focus` window: a second
/// Enter after submit must not submit again.
#[test]
fn prompt_enter_submits_once() {
    use super::{PassphrasePrompt, PromptAction};
    let ctx = Context::default();
    let mut prompt = PassphrasePrompt::default();
    prompt.open();
    prompt.input = "pw".to_owned();
    let mut actions = Vec::new();
    for (i, events) in [Vec::new(), enter(), enter()].into_iter().enumerate() {
        let mut action = PromptAction::None;
        let out = ctx.run_ui(
            RawInput {
                events,
                ..RawInput::default()
            },
            |ui| {
                action = prompt.show(ui.ctx(), "Unlock");
            },
        );
        out.drop_without_applying_deltas();
        actions.push((i, action, prompt.input.clone()));
    }
    assert_eq!(actions[0].1, PromptAction::None);
    assert_eq!(actions[1].1, PromptAction::Submit("pw".to_owned()));
    assert_eq!(actions[2].1, PromptAction::None);
}
