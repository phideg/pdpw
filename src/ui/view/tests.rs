//! Headless frame tests for the full view: search stepping moves the editor
//! cursor and scrolls the hit into view.

use std::fmt::Write as _;
use std::ops::Range;
use std::sync::Arc;

use eframe::egui::scroll_area::State as ScrollState;
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{Context, Pos2, RawInput, Rect, vec2};

use super::*;
use crate::storage::{PathLock, StorePath};

fn store_text(tag: &str, text: &str) -> (std::path::PathBuf, SharedPathLock, AppState) {
    let dir = std::env::temp_dir().join(format!("pdpw-view-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = AppState::new(StorePath::new(path).expect("valid path"));
    state.create_confirmed = true;
    state.unlock("pw".to_owned(), &lock);
    while !state.poll_unlock() {
        std::thread::yield_now();
    }
    state
        .document_mut()
        .expect("open")
        .sync_from_editor(text.to_owned(), 0);
    (dir, lock, state)
}

/// Run one frame of the whole view and read the editor cursor afterwards.
fn frame(
    ctx: &Context,
    view: &mut View,
    state: &mut AppState,
    lock: &SharedPathLock,
) -> (Option<Range<usize>>, f32) {
    let time = ctx.input(|i| i.time) + 0.25;
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        time: Some(time),
        ..RawInput::default()
    };
    let mut cursor = None;
    let mut scroll = 0.0;
    let out = ctx.run_ui(input, |ui| {
        CentralPanel::default().show(ui, |ui| {
            view.show(ui, state, lock);
            let id = view.editor_id.expect("editor drew");
            cursor = TextEditState::load(ui.ctx(), id)
                .and_then(|state| state.cursor.char_range())
                .map(|range| {
                    let [start, end] = range.sorted_cursors();
                    start.index.0..end.index.0
                });
            scroll = view
                .scroll_id
                .and_then(|id| ScrollState::load(ui.ctx(), id))
                .map_or(0.0, |state| state.clamped_offset().y);
        });
    });
    out.drop_without_applying_deltas();
    (cursor, scroll)
}

/// Typing a needle selects the first hit, and stepping moves the cursor to
/// the next hit; hits far down in a long document are scrolled into view.
#[test]
fn stepping_selects_hits_and_moves_the_cursor() {
    let mut text = String::new();
    for line in 0..200 {
        let _ = writeln!(text, "line {line} filler filler");
    }
    let target = text.find("line 180").expect("line present");
    text.push_str("last line with needle here\n");
    let (dir, lock, mut state) = store_text("step", &text);
    let mut view = View::default();
    let ctx = Context::default();

    // Warm up: widget and panel sizes settle after a frame.
    let _ = frame(&ctx, &mut view, &mut state, &lock);
    let _ = frame(&ctx, &mut view, &mut state, &lock);

    state.set_search("needle".to_owned());
    let (cursor, _) = frame(&ctx, &mut view, &mut state, &lock);
    let first = text[target..].find("needle").expect("hit") + target;
    assert_eq!(cursor, Some(first..first + 6), "first hit selected");

    // Step: with one hit, next wraps back to the same hit.
    state.search_next();
    let (cursor, _) = frame(&ctx, &mut view, &mut state, &lock);
    assert_eq!(cursor, Some(first..first + 6));

    // Step through the many 'filler' hits; the cursor follows each one.
    state.set_search("filler".to_owned());
    let (cursor, _) = frame(&ctx, &mut view, &mut state, &lock);
    let first_filler = text.find("filler").expect("hit");
    assert_eq!(
        cursor,
        Some(first_filler..first_filler + 6),
        "first 'filler' selected"
    );
    for expected in 1..5 {
        state.search_next();
        let (cursor, _) = frame(&ctx, &mut view, &mut state, &lock);
        assert_eq!(state.search_hit(), expected);
        let byte = text.match_indices("filler").nth(expected).expect("hit").0;
        assert_eq!(cursor, Some(byte..byte + 6), "hit {expected} selected");
    }

    state.scrub();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Stepping to a hit below the visible area scrolls the editor so the hit
/// (and thus the caret) comes into view; stepping back up scrolls back.
#[test]
fn stepping_scrolls_the_hit_into_view() {
    let mut text = String::new();
    for line in 0..400 {
        let _ = writeln!(text, "line {line} filler filler");
    }
    let (dir, lock, mut state) = store_text("scroll", &text);
    let mut view = View::default();
    let ctx = Context::default();
    let _ = frame(&ctx, &mut view, &mut state, &lock);
    let _ = frame(&ctx, &mut view, &mut state, &lock);

    state.set_search("line 390 ".to_owned());
    let (cursor, top) = frame(&ctx, &mut view, &mut state, &lock);
    // The first frame after the search only requests the scroll target (it
    // animates); run frames until the animation settles.
    assert_eq!(
        cursor,
        Some(text.find("line 390 ").expect("hit")..text.find("line 390 ").expect("hit") + 9)
    );
    let mut scroll = top;
    for _ in 0..60 {
        let (_, next) = frame(&ctx, &mut view, &mut state, &lock);
        if (next - scroll).abs() < 0.5 {
            break;
        }
        scroll = next;
    }
    assert!(
        scroll > 0.0,
        "editor scrolled down to the hit, got {scroll}"
    );

    state.set_search("line 0 ".to_owned());
    for _ in 0..60 {
        let _ = frame(&ctx, &mut view, &mut state, &lock);
    }
    let (_, back) = frame(&ctx, &mut view, &mut state, &lock);
    assert!(back < scroll, "scrolled back up: {back} < {scroll}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// One frame with raw events, returning cursor and the Find-field id.
fn frame_events(
    ctx: &Context,
    view: &mut View,
    state: &mut AppState,
    lock: &SharedPathLock,
    events: Vec<eframe::egui::Event>,
) -> (Option<Range<usize>>, Option<eframe::egui::Id>) {
    let time = ctx.input(|i| i.time) + 0.25;
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        time: Some(time),
        events,
        ..RawInput::default()
    };
    let mut cursor = None;
    let out = ctx.run_ui(input, |ui| {
        CentralPanel::default().show(ui, |ui| {
            view.show(ui, state, lock);
            cursor = view
                .editor_id
                .and_then(|id| TextEditState::load(ui.ctx(), id))
                .and_then(|state| state.cursor.char_range())
                .map(|range| {
                    let [start, end] = range.sorted_cursors();
                    start.index.0..end.index.0
                });
        });
    });
    out.drop_without_applying_deltas();
    (cursor, view.find_id)
}

/// Typing into the Find field selects the first hit and moves the cursor
/// there; pressing Enter then steps forward, Shift+Enter steps back.
#[test]
fn typing_in_find_field_selects_and_steps_hits() {
    use eframe::egui::{Event, Key, Modifiers};

    let text = "alpha needle beta needle gamma needle";
    let (dir, lock, mut state) = store_text("find", text);
    let mut view = View::default();
    let ctx = Context::default();
    let (_, find_id) = frame_events(&ctx, &mut view, &mut state, &lock, Vec::new());
    let find_id = find_id.expect("find field drawn");

    // Click-like focus: request focus on the Find field and type the needle.
    ctx.memory_mut(|mem| mem.request_focus(find_id));
    for ch in "needle".chars() {
        frame_events(
            &ctx,
            &mut view,
            &mut state,
            &lock,
            vec![Event::Text(ch.to_string())],
        );
    }
    let hit1 = text.find("needle").expect("hit 1");
    let hit2 = text.find("beta needle").expect("hit 2") + 5;
    assert_eq!(state.search, "needle");
    let (cursor, _) = frame_events(&ctx, &mut view, &mut state, &lock, Vec::new());
    assert_eq!(cursor, Some(hit1..hit1 + 6), "first hit selected");

    // Enter steps forward (and drops focus from the field).
    let enter = |modifiers: Modifiers| {
        let mut events = vec![Event::ModifiersChanged(modifiers)];
        events.extend([
            Event::Key {
                key: Key::Enter,
                physical_key: Some(Key::Enter),
                pressed: true,
                repeat: false,
                modifiers,
            },
            Event::Key {
                key: Key::Enter,
                physical_key: Some(Key::Enter),
                pressed: false,
                repeat: false,
                modifiers,
            },
        ]);
        events
    };
    let _ = frame_events(&ctx, &mut view, &mut state, &lock, enter(Modifiers::NONE));
    assert_eq!(state.search_hit(), 1);
    let (cursor, _) = frame_events(&ctx, &mut view, &mut state, &lock, Vec::new());
    assert_eq!(cursor, Some(hit2..hit2 + 6), "second hit selected");

    // Enter again without focus is a no-op.
    let _ = frame_events(&ctx, &mut view, &mut state, &lock, enter(Modifiers::NONE));
    assert_eq!(state.search_hit(), 1);

    // Shift+Enter steps back (it also surrenders the field's focus).
    ctx.memory_mut(|mem| mem.request_focus(find_id));
    let _ = frame_events(&ctx, &mut view, &mut state, &lock, enter(Modifiers::SHIFT));
    assert_eq!(state.search_hit(), 0, "Shift+Enter wraps back");
    let (cursor, _) = frame_events(&ctx, &mut view, &mut state, &lock, Vec::new());
    assert_eq!(cursor, Some(hit1..hit1 + 6));

    // Refocus, Shift+Enter again: wraps to the last hit.
    ctx.memory_mut(|mem| mem.request_focus(find_id));
    let _ = frame_events(&ctx, &mut view, &mut state, &lock, enter(Modifiers::SHIFT));
    assert_eq!(state.search_hit(), 2);

    state.scrub();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ctrl_f_moves_the_cursor_into_the_find_field() {
    use eframe::egui::{Event, Key, Modifiers};

    let text = "alpha needle beta needle";
    let (dir, lock, mut state) = store_text("ctrl-f", text);
    let ctx = Context::default();
    let mut view = View::default();
    let (_, find_id) = frame_events(&ctx, &mut view, &mut state, &lock, Vec::new());
    let find_id = find_id.expect("find field drawn");
    assert!(
        !ctx.memory(|mem| mem.has_focus(find_id)),
        "the Find field starts unfocused"
    );

    let press = |key: Key, modifiers: Modifiers| {
        let mut events = vec![Event::ModifiersChanged(modifiers)];
        events.extend([
            Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            },
            Event::Key {
                key,
                physical_key: Some(key),
                pressed: false,
                repeat: false,
                modifiers,
            },
        ]);
        events
    };

    // Ctrl+F moves focus into the Find field.
    let _ = frame_events(
        &ctx,
        &mut view,
        &mut state,
        &lock,
        press(Key::F, Modifiers::COMMAND),
    );
    let _ = frame_events(&ctx, &mut view, &mut state, &lock, Vec::new());
    assert!(
        ctx.memory(|mem| mem.has_focus(find_id)),
        "Ctrl+F must focus the Find field"
    );

    // Typing now goes into the search, not the editor.
    for ch in "needle".chars() {
        let _ = frame_events(
            &ctx,
            &mut view,
            &mut state,
            &lock,
            vec![Event::Text(ch.to_string())],
        );
    }
    assert_eq!(state.search, "needle");
    let hit1 = text.find("needle").expect("hit 1");
    let (cursor, _) = frame_events(&ctx, &mut view, &mut state, &lock, Vec::new());
    assert_eq!(cursor, Some(hit1..hit1 + 6));

    state.scrub();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn window_title_and_status_bar_show_version_and_full_path() {
    let (dir, lock, mut state) = store_text("title", "hello");
    let ctx = Context::default();
    let mut view = View::default();
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
        time: Some(0.5),
        ..RawInput::default()
    };
    let out = ctx.run_ui(input, |ui| {
        CentralPanel::default().show(ui, |ui| {
            view.show(ui, &mut state, &lock);
        });
    });
    let title_cmds: Vec<_> = out
        .viewport_output
        .values()
        .flat_map(|vp| vp.commands.clone())
        .collect();
    assert!(
        title_cmds.iter().any(|cmd| matches!(
            cmd,
            eframe::egui::ViewportCommand::Title(title) if *title == View::window_title()
        )),
        "expected the window title command, got {title_cmds:?}"
    );
    let title = View::window_title();
    assert!(title.starts_with("pdpw "), "{title}");
    assert!(title.contains(env!("CARGO_PKG_VERSION")), "{title}");

    let full = state.display_path();
    assert!(full.ends_with("store.pdpw"), "{full}");
    assert!(std::path::Path::new(&full).is_absolute(), "{full}");
    let mut labels = Vec::new();
    for clipped in &out.shapes {
        collect_text(&clipped.shape, &mut labels);
    }
    assert!(
        labels.contains(&full),
        "status bar should show {full}, labels: {labels:?}"
    );
    out.drop_without_applying_deltas();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A missing store asks for confirmation before the passphrase prompt: the
/// create dialog is shown, the passphrase prompt stays hidden, and nothing is
/// created while the dialog is open. Declining quits without creating a file.
#[test]
fn missing_store_asks_before_creating() {
    let dir = std::env::temp_dir().join(format!("pdpw-view-ask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = AppState::new(StorePath::new(path.clone()).expect("valid path"));
    let ctx = Context::default();
    let mut view = View::default();
    // The window is laid out on the second frame; run two.
    let mut labels = Vec::new();
    for time in [0.5_f64, 0.75] {
        labels.clear();
        let out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                time: Some(time),
                ..RawInput::default()
            },
            |ui| {
                CentralPanel::default().show(ui, |ui| {
                    view.show(ui, &mut state, &lock);
                });
            },
        );
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut labels);
        }
        out.drop_without_applying_deltas();
    }
    assert!(
        labels.iter().any(|label| label.contains("Create")),
        "the create confirmation should be shown, labels: {labels:?}"
    );
    assert!(view.create.visible, "create dialog is open");
    assert!(!view.prompt.visible, "passphrase prompt waits for consent");
    assert!(!path.exists(), "no file is created before consent");
    assert!(!state.quit);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Collect every text string drawn by `shape`, descending into groups.
fn collect_text(shape: &eframe::egui::Shape, out: &mut Vec<String>) {
    match shape {
        eframe::egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
        eframe::egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_text(shape, out);
            }
        }
        _ => {}
    }
}

/// After `Create` is pressed the passphrase prompt opens in the same frame
/// (with the create dialog closed), and the submitted passphrase creates the
/// store.
#[test]
fn create_opens_the_passphrase_prompt_and_unlock() {
    use eframe::egui::Event;
    let dir = std::env::temp_dir().join(format!("pdpw-view-create-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = AppState::new(StorePath::new(path.clone()).expect("valid path"));
    let ctx = Context::default();
    let mut view = View::default();
    let mut time = 0.5_f64;
    let mut run = |view: &mut View, state: &mut AppState, events: Vec<Event>| {
        time += 0.25;
        let out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                time: Some(time),
                events,
                ..RawInput::default()
            },
            |ui| {
                CentralPanel::default().show(ui, |ui| {
                    view.show(ui, state, &lock);
                });
            },
        );
        out.drop_without_applying_deltas();
    };

    // Two frames lay out the create dialog and select `Create`.
    run(&mut view, &mut state, Vec::new());
    run(&mut view, &mut state, Vec::new());
    assert!(view.create.visible, "create dialog shown");
    assert!(!view.prompt.visible);

    // Enter on the preselected `Create` button confirms; the prompt must be
    // visible in the very same frame.
    run(&mut view, &mut state, enter_events());
    assert!(!view.create.visible, "create dialog closed after Create");
    assert!(view.prompt.visible, "passphrase prompt opened after Create");
    assert!(state.create_confirmed, "consent recorded");
    assert!(
        !path.exists(),
        "still nothing written before the passphrase"
    );

    // Submitting the passphrase in the prompt creates the store.
    view.prompt.input = "pw".to_owned();
    run(&mut view, &mut state, Vec::new());
    run(&mut view, &mut state, Vec::new());
    run(&mut view, &mut state, enter_events());
    while !state.poll_unlock() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(state.is_open(), "store opened after passphrase");
    assert!(path.exists(), "store file created");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The `Create` button is preselected: it holds the keyboard focus once the
/// dialog is laid out, so `Enter` confirms. `Tab` moves the focus to `Cancel`,
/// and `Enter` on `Cancel` quits without creating anything.
#[test]
fn create_button_is_preselected() {
    use eframe::egui::Event;
    let dir = std::env::temp_dir().join(format!("pdpw-view-preselect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = AppState::new(StorePath::new(path.clone()).expect("valid path"));
    let ctx = Context::default();
    let mut view = View::default();
    let mut time = 0.5_f64;
    let mut run = |view: &mut View, state: &mut AppState, events: Vec<Event>| {
        time += 0.25;
        let out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                time: Some(time),
                events,
                ..RawInput::default()
            },
            |ui| {
                CentralPanel::default().show(ui, |ui| {
                    view.show(ui, state, &lock);
                });
            },
        );
        out.drop_without_applying_deltas();
    };
    let focused = |ctx: &Context| ctx.memory(eframe::egui::Memory::focused);

    run(&mut view, &mut state, Vec::new());
    run(&mut view, &mut state, Vec::new());
    let create = focused(&ctx).expect("a widget has focus");
    assert!(view.create.visible, "create dialog shown");
    assert!(
        view.create.is_button(create, &ctx),
        "the focused widget is a dialog button"
    );
    assert!(
        view.create.create_is_focused(&ctx),
        "Create is preselected, focused: {create:?}"
    );
    assert!(!view.prompt.visible, "no prompt before consent");

    // Tab moves the focus to `Cancel`; Enter then declines and quits.
    run(&mut view, &mut state, tab_events());
    assert!(
        !view.create.create_is_focused(&ctx),
        "Tab moved the focus off Create"
    );
    run(&mut view, &mut state, enter_events());
    assert!(state.quit, "Enter on Cancel quits");
    assert!(!view.create.visible);
    assert!(!path.exists(), "nothing is created when declining");
    assert!(!view.prompt.visible);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Clicking the `Create` button with the mouse also opens the passphrase
/// prompt: the click is what the user does in the dialog.
#[test]
fn clicking_create_opens_the_passphrase_prompt() {
    use eframe::egui::{Event, PointerButton};
    let dir = std::env::temp_dir().join(format!("pdpw-view-click-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("store.pdpw");
    let lock: SharedPathLock = Arc::new(PathLock::new());
    let mut state = AppState::new(StorePath::new(path.clone()).expect("valid path"));
    let ctx = Context::default();
    let mut view = View::default();
    let mut time = 0.5_f64;
    let mut run = |view: &mut View, state: &mut AppState, events: Vec<Event>| {
        time += 0.25;
        let out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                time: Some(time),
                events,
                ..RawInput::default()
            },
            |ui| {
                CentralPanel::default().show(ui, |ui| {
                    view.show(ui, state, &lock);
                });
            },
        );
        out.drop_without_applying_deltas();
    };

    // The dialog is centred in the window; lay it out for a few frames so the
    // window position and the button's rect have settled.
    for _ in 0..5 {
        run(&mut view, &mut state, Vec::new());
        assert!(view.create.visible, "create dialog shown");
    }
    let id = view.create.create_id().expect("Create button laid out");
    let pos = ctx
        .read_response(id)
        .expect("button response")
        .rect
        .center();
    let button = |pressed: bool| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: eframe::egui::Modifiers::NONE,
    };

    // Press and release on the Create button.
    run(
        &mut view,
        &mut state,
        vec![Event::PointerMoved(pos), button(true)],
    );
    assert!(view.create.visible, "still asking while the button is held");
    assert!(!state.create_confirmed);
    run(&mut view, &mut state, vec![button(false)]);
    assert!(!view.create.visible, "create dialog closed after click");
    assert!(view.prompt.visible, "passphrase prompt opened after click");
    assert!(state.create_confirmed, "consent recorded");
    assert!(!path.exists(), "nothing written before the passphrase");

    // The closed dialog's button no longer holds the focus.
    run(&mut view, &mut state, Vec::new());
    assert!(!ctx.memory(|m| m.has_focus(id)), "Create lost the focus");
    let _ = std::fs::remove_dir_all(&dir);
}

fn tab_events() -> Vec<eframe::egui::Event> {
    use eframe::egui::{Event, Key, Modifiers};
    vec![
        Event::Key {
            key: Key::Tab,
            physical_key: Some(Key::Tab),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
        Event::Key {
            key: Key::Tab,
            physical_key: Some(Key::Tab),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn enter_events() -> Vec<eframe::egui::Event> {
    use eframe::egui::{Event, Key, Modifiers};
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

fn key_events(key: eframe::egui::Key) -> Vec<eframe::egui::Event> {
    use eframe::egui::{Event, Modifiers};
    vec![
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

/// F1 opens the about screen, which lists the version, authors, git hash,
/// Rust version and every dependency with its version; Escape closes it.
#[test]
fn f1_opens_the_about_screen_and_escape_closes_it() {
    use crate::ui::about::{AUTHORS, DEPENDENCIES, GIT_HASH, RUSTC_VERSION, VERSION};
    let (dir, lock, mut state) = store_text("about", "hello");
    let ctx = Context::default();
    let mut view = View::default();
    let mut time = 0.5_f64;
    let mut run = |view: &mut View, state: &mut AppState, events: Vec<eframe::egui::Event>| {
        time += 0.25;
        let out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0))),
                time: Some(time),
                events,
                ..RawInput::default()
            },
            |ui| {
                CentralPanel::default().show(ui, |ui| {
                    view.show(ui, state, &lock);
                });
            },
        );
        let mut labels = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut labels);
        }
        out.drop_without_applying_deltas();
        labels
    };

    let labels = run(&mut view, &mut state, Vec::new());
    assert!(!view.about.visible, "about screen starts closed");
    assert!(!labels.iter().any(|l| l == "About pdpw"), "{labels:?}");

    let _ = run(&mut view, &mut state, key_events(eframe::egui::Key::F1));
    // The window lays out over a couple of frames.
    let mut labels = Vec::new();
    for _ in 0..3 {
        labels = run(&mut view, &mut state, Vec::new());
    }
    assert!(view.about.visible, "F1 opens the about screen");
    assert!(
        labels
            .iter()
            .any(|l| l.contains(&format!("pdpw {VERSION}"))),
        "{labels:?}"
    );
    assert!(
        labels.iter().any(|l| l.contains(AUTHORS)),
        "authors in {labels:?}"
    );
    assert!(
        labels.iter().any(|l| l.contains(GIT_HASH)),
        "git hash in {labels:?}"
    );
    assert!(
        labels.iter().any(|l| l == RUSTC_VERSION),
        "rust in {labels:?}"
    );
    // The dependency list scrolls: the first rows are drawn, and a mouse
    // wheel scroll brings the last row into view.
    let (first, first_version) = DEPENDENCIES[0];
    assert!(
        labels.iter().any(|l| l == first),
        "{first} missing in {labels:?}"
    );
    assert!(labels.iter().any(|l| l == first_version), "{labels:?}");
    let (name, version) = DEPENDENCIES[DEPENDENCIES.len() - 1];
    assert!(
        !labels.iter().any(|l| l == name),
        "last row clipped: {labels:?}"
    );
    let over_grid = eframe::egui::pos2(450.0, 420.0);
    let _ = run(
        &mut view,
        &mut state,
        vec![eframe::egui::Event::PointerMoved(over_grid)],
    );
    let _ = run(
        &mut view,
        &mut state,
        vec![eframe::egui::Event::MouseWheel {
            unit: eframe::egui::MouseWheelUnit::Point,
            delta: eframe::egui::vec2(0.0, -500.0),
            modifiers: eframe::egui::Modifiers::NONE,
            phase: eframe::egui::TouchPhase::Move,
            source: eframe::egui::MouseWheelSource::Wheel,
        }],
    );
    let mut labels = Vec::new();
    for _ in 0..5 {
        labels = run(&mut view, &mut state, Vec::new());
    }
    assert!(
        labels.iter().any(|l| l == name) && labels.iter().any(|l| l == version),
        "scrolling shows {name} {version}: {labels:?}"
    );

    let _ = run(&mut view, &mut state, key_events(eframe::egui::Key::Escape));
    let labels = run(&mut view, &mut state, Vec::new());
    assert!(!view.about.visible, "Escape closes the about screen");
    assert!(
        !labels.iter().any(|l| l == "About pdpw"),
        "still shown: {labels:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn command_key(key: Key) -> Vec<egui::Event> {
    let modifiers = egui::Modifiers::COMMAND;
    vec![
        egui::Event::ModifiersChanged(modifiers),
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        },
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers,
        },
    ]
}

fn quit_frame(
    ctx: &Context,
    view: &mut View,
    state: &mut AppState,
    lock: &SharedPathLock,
    events: Vec<egui::Event>,
    close: bool,
) -> Vec<egui::ViewportCommand> {
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        time: Some(ctx.input(|i| i.time) + 0.25),
        events,
        ..RawInput::default()
    };
    if close {
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
    }
    let out = ctx.run_ui(input, |ui| {
        CentralPanel::default().show(ui, |ui| {
            view.show(ui, state, lock);
        });
    });
    let commands = out
        .viewport_output
        .values()
        .flat_map(|vp| vp.commands.clone())
        .collect();
    out.drop_without_applying_deltas();
    commands
}

#[test]
fn dirty_quit_paths_are_confirmed_and_cancel_keeps_changes() {
    for (tag, events, close) in [
        ("quit-shortcut", command_key(Key::Q), false),
        ("quit-escape", key_events(Key::Escape), false),
        ("quit-window", Vec::new(), true),
    ] {
        let (dir, lock, mut state) = store_text(tag, "unsaved");
        assert!(state.is_dirty());
        let ctx = Context::default();
        let mut view = View::default();
        let commands = quit_frame(&ctx, &mut view, &mut state, &lock, events, close);
        assert!(view.quit_state == QuitState::Confirming, "{tag}");
        assert!(!state.quit);
        assert!(
            !commands.contains(&egui::ViewportCommand::Close),
            "{tag}: {commands:?}"
        );
        if close {
            assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        }
        quit_frame(
            &ctx,
            &mut view,
            &mut state,
            &lock,
            key_events(Key::Escape),
            false,
        );
        assert!(view.quit_state != QuitState::Confirming);
        assert!(!state.quit);
        assert!(state.is_dirty());
        assert_eq!(state.document().unwrap().text(), "unsaved");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn confirmation_discard_closes_and_native_repeat_is_cancelled() {
    let (dir, lock, mut state) = store_text("discard", "unsaved");
    let ctx = Context::default();
    let mut view = View::default();
    quit_frame(
        &ctx,
        &mut view,
        &mut state,
        &lock,
        command_key(Key::Q),
        false,
    );
    let cmds = quit_frame(&ctx, &mut view, &mut state, &lock, Vec::new(), true);
    assert!(cmds.contains(&egui::ViewportCommand::CancelClose));
    for _ in 0..3 {
        quit_frame(&ctx, &mut view, &mut state, &lock, Vec::new(), false);
    }
    // Select and activate the discard button by its rendered location.
    let out = ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            ..RawInput::default()
        },
        |ui| {
            CentralPanel::default().show(ui, |ui| view.show(ui, &mut state, &lock));
        },
    );
    let pos = out
        .shapes
        .iter()
        .find_map(|s| find_text(&s.shape, "Discard and quit"))
        .expect("discard button");
    out.drop_without_applying_deltas();
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    quit_frame(
        &ctx,
        &mut view,
        &mut state,
        &lock,
        vec![egui::Event::PointerMoved(pos), button(true)],
        false,
    );
    let cmds = quit_frame(
        &ctx,
        &mut view,
        &mut state,
        &lock,
        vec![button(false)],
        false,
    );
    assert!(cmds.contains(&egui::ViewportCommand::Close));
    assert!(state.quit && view.quit_state == QuitState::Approved);
    let cmds = quit_frame(&ctx, &mut view, &mut state, &lock, Vec::new(), true);
    assert!(!cmds.contains(&egui::ViewportCommand::CancelClose));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn shortcuts_are_suppressed_when_dialogs_are_visible() {
    for dialog in ["about", "change", "prompt", "create", "confirm"] {
        let (dir, _lock, mut state) = store_text(&format!("suppressed-{dialog}"), "unsaved");
        let ctx = Context::default();
        let mut view = View::default();
        state.apply(AppCommand::ToggleEdit);
        match dialog {
            "about" => view.about.open(),
            "change" => view.change.open(),
            "prompt" => view.prompt.open(),
            "create" => view.create.open(),
            _ => view.quit_state = QuitState::Confirming,
        }
        for key in [Key::E, Key::S, Key::Z, Key::Y, Key::F, Key::Q] {
            let input = RawInput {
                events: command_key(key),
                ..RawInput::default()
            };
            ctx.run_ui(input, |_ui| view.handle_shortcuts(&ctx, &mut state))
                .drop_without_applying_deltas();
            assert!(state.mode.is_editing(), "{dialog}: {key:?}");
            assert!(state.is_dirty(), "{dialog}: {key:?}");
            assert!(!state.quit, "{dialog}: {key:?}");
            assert!(!view.focus_find, "{dialog}: {key:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn save_shortcut_is_disabled_in_read_only_even_with_unsaved_changes() {
    let (dir, lock, mut state) = store_text("readonly-save", "unsaved");
    let path = state.path.as_path().to_owned();
    let before = std::fs::read(&path).unwrap();
    let ctx = Context::default();
    let mut view = View::default();
    assert!(!state.mode.is_editing());
    quit_frame(
        &ctx,
        &mut view,
        &mut state,
        &lock,
        command_key(Key::S),
        false,
    );
    assert!(state.is_dirty());
    assert_eq!(std::fs::read(path).unwrap(), before);
    state.apply(AppCommand::ToggleEdit);
    quit_frame(
        &ctx,
        &mut view,
        &mut state,
        &lock,
        command_key(Key::S),
        false,
    );
    assert!(!state.is_dirty());
    let _ = std::fs::remove_dir_all(dir);
}

fn find_text(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
    match shape {
        egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() / 2.0),
        egui::Shape::Vec(v) => v.iter().find_map(|shape| find_text(shape, label)),
        _ => None,
    }
}

#[test]
fn save_and_quit_persists_dirty_document() {
    let (dir, lock, mut state) = store_text("save-quit", "unsaved data");
    let path = state.path.as_path().to_path_buf();
    let ctx = Context::default();
    let mut view = View::default();
    quit_frame(
        &ctx,
        &mut view,
        &mut state,
        &lock,
        command_key(Key::Q),
        false,
    );
    for _ in 0..4 {
        quit_frame(&ctx, &mut view, &mut state, &lock, Vec::new(), false);
    }
    let out = ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            ..RawInput::default()
        },
        |ui| {
            CentralPanel::default().show(ui, |ui| view.show(ui, &mut state, &lock));
        },
    );
    let pos = out
        .shapes
        .iter()
        .find_map(|shape| find_text(&shape.shape, "Save and quit"))
        .unwrap();
    out.drop_without_applying_deltas();
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    quit_frame(
        &ctx,
        &mut view,
        &mut state,
        &lock,
        vec![egui::Event::PointerMoved(pos), button(true)],
        false,
    );
    let commands = quit_frame(
        &ctx,
        &mut view,
        &mut state,
        &lock,
        vec![button(false)],
        false,
    );
    assert!(commands.contains(&egui::ViewportCommand::Close));
    assert!(!state.is_dirty());
    assert_eq!(
        crate::storage::read_text(&path, "pw").unwrap().text,
        "unsaved data"
    );
    let _ = std::fs::remove_dir_all(dir);
}
