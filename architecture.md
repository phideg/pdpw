# pdpw architecture

This document describes how pdpw is put together: the module layering, the
application state machine, the `.pdpw` file format and key schedule, and the
storage and UI layers.

pdpw is a Rust crate (`pdpw`) that builds both a library (`pdpw`) and a
binary (`pdpw`). The binary is a thin eframe/egui shell around the library.

## Module layout

```text
src/
├── main.rs          binary entry point: CLI → AppState → eframe::run_native
├── lib.rs           crate root, module exports, #![forbid(unsafe_code)]
├── cli/mod.rs       clap argument parsing, resolves the store path
├── cleanup.rs       end-of-process scrub + clipboard clear
├── search.rs        pure case-insensitive match finder (byte ranges)
├── app/
│   ├── mod.rs           AppState, Phase, Mode, AppCommand, OpenStore, AppError
│   ├── logic.rs         state transitions (unlock, apply, save, undo, redo)
│   ├── search.rs        search needle, current hit, next/prev stepping
│   ├── document.rs      editable text + undo/redo history
│   ├── scrub.rs         plaintext wipe on exit
│   └── tests.rs         state-machine tests (no egui involved)
├── encryption/
│   ├── mod.rs           seal/open, key schedule, threat model
│   ├── header.rs        fixed-size self-describing header
│   ├── age_file.rs      reading the legacy age passphrase format
│   └── tests.rs         round-trip, tamper, and format tests
├── storage/
│   ├── mod.rs           read_text / write_text, atomic write, StorePath
│   ├── path.rs          StorePath newtype, path validation
│   └── lock.rs          in-process path lock registry
└── ui/
    ├── mod.rs           module exports
    ├── view.rs          top-level view: toolbar, editor, status bar, shortcuts
    ├── view/tests.rs    headless egui tests: search stepping, cursor, scrolling
    ├── editor.rs        TextEdit widget with highlighting layouter
    ├── editor/tests.rs  headless egui tests: cursor selection from a byte range
    ├── highlight.rs     pure span logic: keywords and search matches
    ├── passphrase.rs    modal passphrase prompt and change-passphrase dialog
    ├── passphrase/tests.rs  headless egui tests for Enter handling
    └── theme.rs         palettes, mode visuals, editor border
```

Dependencies point inward:

```text
ui ──▶ app ──▶ storage ──▶ encryption
        │
        └──▶ storage
cli ──▶ storage (path resolution only)
```

- `ui` renders `AppState` and converts input into `AppCommand`s. It never
  performs state transitions or crypto itself.
- `app` owns the state machine and is UI-free; its tests run without a window.
- `storage` owns the filesystem: path validation, locking, atomic writes.
- `encryption` owns the on-disk format and key schedule and knows nothing about
  the filesystem.

`#![forbid(unsafe_code)]` is set crate-wide. Clippy runs with `all` and
`pedantic` denied (`module_name_repetitions` and `missing_errors_doc` are
allowed), and rustc warnings are denied in `Cargo.toml`.

### Cleanup on exit

The previous implementation installed a forwarding `GlobalAlloc` that filled
freed memory with `0xFF`. Registering a global allocator requires `unsafe`, so
that approach is not available here. Instead:

- `AppState::scrub` (app/scrub.rs) wipes the document text, the last-recorded
  baseline, every undo/redo snapshot, the search needle, and the passphrase.
  `Document::scrub` overwrites the `String` buffers in place with `zeroize`
  rather than replacing them, so the wiped allocation is not left holding the
  old contents.
- `PdpwApp::on_exit` (main.rs) calls `state.scrub()` and then
  `cleanup::on_exit(skip_clipboard)`, which clears the OS clipboard through
  `arboard` unless `--skip-clipboard-cleanup` was passed. A clipboard failure
  is printed to stderr but does not change the exit status.

The clipboard clear is best-effort: on headless or restricted sessions the
clipboard may be unavailable, in which case the error is reported and ignored.
`zeroize` is best-effort too — the compiler is not prevented from optimizing
away writes to memory that is never read again, so copies of a secret may
survive in freed heap memory or in swap.

## Application lifecycle

`main.rs`:

1. Parse arguments with `clap` (`Cli::parse_args`). `--skip-clipboard-cleanup`
   is carried on `Cli` and into `PdpwApp`.
2. Resolve the store path via `Cli::store_path`: an explicit argument through
   `storage::resolve_store_path`, otherwise `storage::pick_default_store` (see
   "Default store resolution").
   Invalid paths exit with code `2`.
3. Create a `SharedPathLock` (`Arc<PathLock>`) and `AppState::new(path)`, which
   starts in `Phase::PassphrasePrompt`, `Mode::ReadOnly`.
4. Run eframe with a 900×640 viewport; the view sets the window title
   (`pdpw <version>`) on its first frame. `PdpwApp::ui` delegates every frame to
   `View::show`; `PdpwApp::on_exit` runs the closure scrub and clipboard clear.

### State machine

```text
PassphrasePrompt ──submit──▶ Unlocking ──ok──▶ ReadOnly ──toggle──▶ Editing
       ▲                        │               │                   │
       └──── wrong passphrase ──┘               └─── save/quit ─────┘
```

- `AppState.phase` is `Phase::PassphrasePrompt`, `Phase::Unlocking(rx)` or
  `Phase::Open(OpenStore)`. `OpenStore` holds the `Document` and the
  `LockGuard` that keeps the path locked for as long as the store is open.
  `Unlocking` holds the receiving end of a channel from the worker thread
  that is decrypting the store; `AppState::poll_unlock` reads it and moves
  to `Open` or back to `PassphrasePrompt` with an error.
- `AppState.mode` is `ReadOnly` (the default) or `Editing`.
- The passphrase is kept in `AppState.passphrase: Option<Zeroizing<String>>`
  after a successful unlock so saves do not re-prompt. It is zeroized on drop.
- `View` translates input into `AppCommand` values (`ToggleEdit`, `Save`,
  `Undo`, `Redo`, `SearchNext`, `SearchPrev`, `Quit`, `None`), which
  `AppState::apply` handles. `apply` returns whether the UI should repaint.
  Shortcuts that only affect the UI (not the state machine) are handled in
  `View`: `Ctrl+F` moves focus into the Find field.
- Changing the passphrase is not a command: the `Change passphrase…` dialog in
  `ui/passphrase.rs` collects old and new passphrases and `View` calls
  `AppState::change_passphrase(old, new)` directly, showing any error inline in
  the dialog.

### Unlock flow (`AppState::unlock`, `unlock_worker`)

Creating a missing store requires consent: if the file does not exist and
`AppState.create_confirmed` is not set, `unlock` writes nothing, returns to the
prompt with `AppError::NotConfirmed` and does not start the worker. The consent
flag is consumed (reset to `false`) by every `unlock` call, so it covers a
single creation.

With consent (or an existing file), `unlock` changes the phase to `Unlocking`
and runs the work below on a named
worker thread (`pdpw-unlock`), so the UI keeps painting and shows a spinner
with a progress label (`AppState.unlocking_label`) instead of a frozen
passphrase prompt. The worker is described by the remaining steps; the UI
calls `poll_unlock` every frame until it reports completion.

1. Wrap the submitted passphrase in `Zeroizing<String>`.
2. If the file exists, `storage::read_text` decrypts it. `EncryptionError::Decryption`
   is mapped to the generic message `wrong passphrase or corrupted file`; any
   other error is shown verbatim.
3. If the file does not exist (only reachable with `create_confirmed`),
   `storage::write_text` creates an empty store
   encrypted with the passphrase.
4. Acquire the path lock. Failure (e.g. already open) leaves the prompt open
   with the lock error.
5. Send the outcome back: `poll_unlock` stores the passphrase, moves to
   `Phase::Open`, resets to `ReadOnly`, and sets a status message, or moves
   back to `PassphrasePrompt` with the error.

### Editing and document model

`Document` (app/document.rs) is the text plus undo/redo history. Snapshots are
full copies of the text, capped at `HISTORY_LIMIT = 200` entries (the oldest
snapshot is dropped when the cap is exceeded). The history
coalesces typing bursts: `record()` captures the text as of the last recorded
snapshot and only pushes a new snapshot when the text has changed since then.

- `sync_from_editor(text, cursor)` replaces the text from the widget and
  updates the cursor. It returns whether the text changed.
- `record()` is called before applying an edit and again when edit mode is
  left, so the next edit becomes a new undo step.
- `undo()` / `redo()` swap snapshots, clamp the cursor, and clear/repopulate the
  opposite stack. A new edit clears redo.
- `is_dirty()` compares the text with the last saved text (`mark_saved`
  records a copy of it). Dirty state is derived, not a flag, so undoing back
  to the saved text (or redoing to it) makes the document clean again.

Undo and redo are only available in edit mode; both `apply` handlers check
`mode.is_editing()`.

### Changing the passphrase (`AppState::change_passphrase`)

Available from edit mode only, and only while the document has no unsaved
changes: `change_passphrase` rejects a dirty document with
`save your changes before changing the passphrase`, because rewriting the store
would otherwise also save those changes. The dialog validates locally first (the new
passphrase is non-empty and matches its repeat); `change_passphrase` then:

1. Re-reads the file with the old passphrase via `storage::read_text`. This
   verifies the old passphrase against the on-disk ciphertext; a decryption
   failure returns `wrong passphrase`, any other error is returned as-is.
2. Rewrites the store with the new passphrase via `storage::write_text`, using
   the in-memory document text. A failure leaves the old file in place and
   returns `save failed: …`.
3. Replaces `AppState.passphrase` with the new one (zeroized on drop), marks the
   document saved, and sets the status message `passphrase changed`.

The work happens synchronously on the UI thread, as `save` does. Errors are
shown inline in the dialog; on success the dialog closes.

### Incremental find (`app/search.rs`, `search.rs`)

`search::find_ranges(text, needle)` is the single implementation of
case-insensitive matching: it returns the byte ranges of all non-overlapping
matches (empty needle → none), with a char-wise fallback when lowercasing would
change byte lengths (non-ASCII text) that maps matches back to original byte
offsets. Both the highlighter (`ui/highlight.rs`) and the state machine use it,
so the highlights and the stepped hits can never disagree.

`AppState` holds the needle (`search`), the index of the current hit
(`search_hit`), and a one-shot `search_select: Option<Range<usize>>`:

- `set_search` / `set_search_changed` are called when the Find field changes:
  the hit index resets to 0 and the first hit is queued in `search_select`.
- `search_next` / `search_prev` (via `AppCommand::SearchNext` /
  `SearchPrev`) move `search_hit` forward/backward, wrapping around, and queue
  the new hit; with no hits they reset to index 0 and select nothing.
- `current_hit()` returns the byte range of the current hit (painted in a
  stronger colour than the other matches), `search_progress()` returns the
  1-based `(current, total)` pair for the `n/total` label, and
  `take_search_select()` hands the queued range to the editor exactly once.

## Encryption

Everything lives in `encryption/`. The on-disk format is a plaintext header
followed by an AEAD ciphertext.

Two formats are accepted when reading: the current one below, and the previous
`pdpw` format, which was an `age` file encrypted to a passphrase (the scrypt
recipient). The format is detected from the file contents: a file starting
with `age-encryption.org/v1` is decrypted as `age` (`encryption/age_file.rs`),
anything else goes through the current header parser. Legacy files can only be
read; the next save writes the current format (the editor never writes `age`).

### File format (version 1)

```text
magic (7)          = "PDPW\0\0\0"
version (u8)       = 1
kem (u8)           = 1 (X25519 + ML-KEM-768, hybrid)
aead (u8)          = 1 (ChaCha20-Poly1305)
kdf (u8)           = 1 (Argon2id)
salt (32)          random, per file
nonce (12)         random, per encryption
ml_kem_ct (1088)   ML-KEM-768 encapsulation of a random shared secret
x25519_epk (32)    ephemeral X25519 public key
ct_len (u32 LE)    length of the ciphertext (u32 little-endian)
ciphertext         ChaCha20-Poly1305 ciphertext + 16-byte tag
```

The fixed header is 1194 bytes (`HEADER_LEN`). The `ct_len` field is outside the
authenticated header bytes; it is validated structurally: `ct_len + 4` must
account for the remainder of the file exactly, so truncation and trailing bytes
are rejected as `Malformed` before any crypto runs.

The exact header bytes are kept in memory (`Header.raw`) and fed to the AEAD as
associated data, so a single changed byte anywhere in the header fails the tag
check. The parser rejects unknown versions and algorithm ids with specific
errors (`UnsupportedVersion`, `UnsupportedKem`, `UnsupportedAead`,
`UnsupportedKdf`) and anything structurally wrong with `Malformed`.

### Key schedule

1. `kek` = Argon2id(passphrase, salt, 32 bytes). Production parameters:
   64 MiB, t=3, p=1. Under `cfg(test)` the parameters are deliberately tiny
   (8 KiB, t=1, p=1) so the test suite exercises the format, not the KDF cost.
2. ML-KEM-768: the 64-byte decapsulation seed is `kek || kek`; the encapsulation
   key is derived from it and encapsulates to `ss_kem`.
3. X25519: the recipient static secret is `kek`; a fresh ephemeral key pair is
   generated per encryption, the public half travels in the header as
   `x25519_epk`, and the diffie-hellman output is `ss_x`. On open, a
   non-contributory shared secret is rejected.
4. `ikm` = `kek || ss_kem || ss_x`; `aead_key` = HKDF-SHA256(ikm, salt,
   info = `"pdpw v1 aead key"`) — 32 bytes.
5. `header || ct_len || ciphertext`, where `ciphertext` =
   ChaCha20-Poly1305(key = `aead_key`, nonce, plaintext, aad = header).

Because the KEM keys are derived from the passphrase, the passphrase is the only
secret and no key pair is stored anywhere. A wrong passphrase yields a different
`kek`, hence different `ss_kem` and `ss_x`, hence a failed AEAD tag.

Every `seal` draws a fresh random salt, nonce, ephemeral X25519 key, and ML-KEM
encapsulation, so encrypting the same plaintext twice with the same passphrase
produces different bytes.

### Secret handling

- `Key` is a 32-byte type whose `Debug` is redacted (`Key(<redacted>)`) and
  whose bytes are zeroized on drop.
- Derived keys and shared secrets are wrapped in `Zeroizing` and dropped as soon
  as they are no longer needed.
- `EncryptionError::Decryption` is the single decryption failure for both a
  wrong passphrase and a tampered file; the two cannot be distinguished.

### Threat model

An attacker who does not know the passphrase cannot decrypt the file, including
an adversary with a quantum computer: recovering `kek` requires breaking both
ML-KEM-768 (post-quantum) and X25519 (classical), and inverting the Argon2id
stretching. Anyone who knows the passphrase can decrypt. There is no protection
against a compromised endpoint (keylogger, memory scraper) or against metadata
such as file size and mtime.

On exit, the plaintext buffers held by the editor are wiped and the clipboard is
cleared (unless `--skip-clipboard-cleanup` is given), but the wipe is
best-effort — see "Cleanup on exit" above. A custom global allocator cannot be
registered because the crate forbids `unsafe`.

## Storage

`storage/` owns filesystem concerns and delegates crypto to `encryption`.

### Store path

`StorePath` is a newtype over a `PathBuf` that is guaranteed to have a file name
and a `.pdpw` extension (case-insensitive). All filesystem entry points take a
`StorePath`, so a raw string cannot reach the crypto layer by accident.

### Default store resolution

An explicit file argument is used as-is (after validation). Without one,
`Cli::store_path` calls `pick_default_store(home, cwd)`:

1. `~/.pdpw/default.pdpw` if it exists,
2. `./default.pdpw` (relative to the working directory) if it exists,
3. otherwise `~/.pdpw/default.pdpw`, which is created on unlock after the
   user confirms the `Create new store?` dialog.

`store_candidates_in(home)` builds that candidate list (home store first); the
home directory comes from `user_home()`: `%USERPROFILE%` on Windows (where
`HOME` is normally unset), `$HOME` elsewhere, with the other variable as a
fallback. It is read at the edge (`Cli` and `default_store_candidates`), so the
search logic itself is pure and tested without touching the process
environment. Without a home directory the
candidate list is just `./default.pdpw`. `write_text` creates a missing parent
directory, so the first unlock into a fresh `~/.pdpw` works; a newly created
`.pdpw` directory is chmodded to `0700` (owner only, like the store file) on
Unix; on Windows the directory inherits the usual per-user ACLs.

### Reading and writing

- `read_text(path, passphrase)` rejects encrypted files larger than 256 MiB before reading (and caps the actual read to handle concurrent growth), decrypts the file, and requires the
  plaintext to be valid UTF-8 (otherwise `StorageError::NotUtf8`; the rejected
  bytes are zeroized). The editor is a text editor, so binary payloads are not
  supported.
- `write_text(path, text, passphrase)` encrypts the text and writes it
  atomically, creating a missing parent directory first: the ciphertext goes to
  an exclusively created unique sibling, is `sync_all`ed, has mode `0o600` on
  Unix, and is then renamed over the target. First-time creation uses a hard
  link to avoid replacing a concurrent creation. Temporary files are removed
  on failure; final-component symlinks are rejected (the check is not race-free).
- `ensure_file(path)` checks that a path exists and is a regular file.

I/O errors are wrapped as `StorageError::Io { path, source }` so the message
names the file involved.

### Path lock

`PathLock` keeps a process-local registry of canonical identities and acquires
an advisory cross-process lock on a persistent sibling `<store>.pdpw.lock` file
using `fs4`. The lock file handle lives in `LockGuard`; the OS releases the lock
when the handle closes or the process exits. A second lock in this process or
another cooperating pdpw process fails with `LockError::AlreadyOpen`. Lock
files are intentionally not removed: unlinking one while locked can let
processes lock different inodes under the same path. Locks are advisory and
only protect against applications that follow the same protocol. Identity is
canonicalized through the nearest existing ancestor, so paths such as
`./default.pdpw` and `default.pdpw` resolve alike in normal cases.

## UI

The UI is egui via `eframe`. Layout is declarative: state lives in `app`, and
the functions in `ui` take `&mut` state and draw. Pure text logic lives in
`highlight`.

### View (`ui/view.rs`)

`View::show` runs once per frame:

1. Collect keyboard shortcuts into `AppCommand`s and apply them.
2. Poll `AppState::poll_unlock` so a finished unlock is drawn in its new
   phase this frame.
3. If the phase is `PassphrasePrompt`, show a centered heading. When the
   store file is missing (`AppState::needs_create`) the `Create new store?`
   dialog (`ui/passphrase.rs`, `View.create`) is shown first instead of the
   passphrase prompt: `Create` sets `AppState.create_confirmed` and opens the
   passphrase prompt, `Cancel`/closing sets `quit`, and nothing is written
   while the dialog is open. Otherwise the modal passphrase prompt is shown.
   A submission calls `AppState::unlock`; a cancel sets `quit`.
4. If the phase is `Unlocking`, close the prompt and show a centered heading,
   a spinner (`egui::Spinner`), and the progress label, requesting a repaint
   about every 16 ms until the worker reports back.
5. If the phase is `Open`, close any lingering prompt and draw the editor:
   - **Toolbar** (top panel): `Edit`/`Switch to read-only` button,
     `Save`, `Change passphrase…` (disabled while the document is dirty),
     `Undo`, `Redo` (edit mode only), and the `Find:` text field bound to
     `AppState.search`, followed by `Prev`/`Next` buttons and the `n/total`
     hit counter. `Ctrl+F` sets `View.focus_find`, which calls
     `Response::request_focus` on the Find field when the toolbar draws it;
     the field's id is remembered from the previous frame (`View.find_id`) for
     that purpose. A change to the field calls `set_search_changed`. `Enter`
     steps forward, `Shift+Enter` steps back; the handler is gated on the
     frame-local key press and on the field having or just having lost focus,
     because plain Enter surrenders the field's focus and `lost_focus` stays
     true for two frames.
   - **Status bar** (bottom panel): mode label (`READ-ONLY` / `EDITING`), an
     `UNSAVED CHANGES` label when `AppState::is_dirty()` is true, the
     transient `AppState.status` message, and the full store path
     (`AppState::display_path`, made absolute against the working directory
     when the store path is relative).
   - **Central panel**: the editor inside a `ScrollArea` that fills the panel,
     with a frame whose fill and border come from the current palette/mode.
6. On quit with unsaved changes, offer save, discard, or cancel; otherwise
   send `ViewportCommand::Close`. Native window-close requests are intercepted too.

7. After drawing the editor in edit mode, `show_change_dialog` shows the
   change-passphrase dialog, if open. The dialog is closed when the mode leaves
   `Editing`, the store is no longer open, or the document becomes dirty.

When the mode changes, `theme::apply` updates the egui visuals once.

The window title is `pdpw <version>` (`View::window_title`, the crate version
from `CARGO_PKG_VERSION`). `View::show` sends it with
`ViewportCommand::Title` on the first frame and whenever it changes (tracked
by `View.last_title`), so it is not re-sent every frame.

### Editor (`ui/editor.rs`)

`editor::show` wraps a multiline `TextEdit` (monospace, code-editor styling,
focus locked) with a custom layouter:

1. Compute keyword spans (`highlight::keyword_spans`) and search-match spans
   (`highlight::find_spans`) and merge them (`highlight::merge_spans`).
2. Build a `LayoutJob` (`build_job`) that walks the merged spans and appends
   plain, keyword, and match sections with the palette's formats. The span that
   is the current search hit (`EditorStyle.current_match`) uses
   `palette.match_current_bg` so it stands out from the other matches.
3. If `EditorStyle.select` holds a byte range (a stepped-to search hit), convert
   it to a character range (`range_to_chars`) and store it as the
   `TextEditState` cursor (`CCursorRange::two`) for the widget's id before the
   widget is drawn, so the caret is placed on the hit. The byte-to-char
   conversion is needed because egui cursors count characters, not bytes.
4. Draw the `TextEdit`. Afterwards, scroll the hit into view explicitly with
   `ui.scroll_to_rect` on the caret rectangle from the returned galley: egui
   only auto-scrolls the caret when the widget itself has focus, which it does
   not when the Find field or a toolbar button was clicked.
5. In read-only mode the widget stays interactive so text can be selected and
   copied, but any mutation is rolled back to the original text after the widget
   runs and `changed` is reported as `false`.

`EditorOutput` reports `changed` and `focused`; the one-shot selection is
consumed by the view (`take_search_select`) and passed into `EditorStyle`.

In the view, a changed buffer is fed back into the document with
`sync_from_editor` followed by `record()`.

### Highlighting (`ui/highlight.rs`)

Pure functions over byte spans, no egui dependency:

- `keyword_spans`: case-insensitive whole-word matching against the fixed
  keyword list (`secret`, `token`, `passwort`, `password`, `user`, `account`,
  `username`, `url`, `key`, `passphrase`). Word boundaries are ASCII
  alphanumerics and `_`, so `password` does not match inside `passwords`.
- `find_spans`: case-insensitive search, a thin wrapper over
  `search::find_ranges` that tags each range as `SpanKind::Match`.
  Overlapping matches are not reported; an empty needle matches nothing.
- `merge_spans`: merges keyword and match spans into a sorted, non-overlapping
  list. At equal starts or on overlap, search matches win so find stays visible.

### Passphrase prompt (`ui/passphrase.rs`)

A modal `Window` anchored center-screen, foreground order, with a password
field (optional `Show` checkbox), an inline error line, and `Unlock`/`Cancel`
buttons. `Enter` submits. The field is focused on the first frame. Closing the
window with its close button is treated as cancel. `open()` and `close()`
zeroize the input buffer.

### Change-passphrase dialog (`ui/passphrase.rs`)

`ChangePassphraseDialog` mirrors the prompt's styling, also center-screen and
foreground. It has `Current passphrase`, `New passphrase`, and
`Repeat new passphrase` fields, one `Show` checkbox, an inline error line, and
`Change`/`Cancel` buttons; `Enter` submits. `show` returns a `ChangeAction`
(`None`, `Submit { old, new }`, or `Cancel`). It validates that the new
passphrase is non-empty and matches the repeat before returning `Submit`; the
view then calls `AppState::change_passphrase` and stores any error returned in
the dialog. `open()` and `close()` zeroize the three fields. It is opened from
the edit-mode toolbar and closed when edit mode is left or the store closes.

`Enter` submits only when the key event arrives in the same frame on the field
that held focus at the start of that frame (`Response::lost_focus` combined with
`Memory::had_focus_last_frame`): egui keeps `lost_focus` true for two frames
after a focus surrender, so a plain `lost_focus() && key_pressed(Enter)` check
re-submits the already consumed fields on a later Enter and reports a bogus
mismatch error. The unlock prompt uses the same guard. Both are covered by
headless egui tests in `ui/passphrase/tests.rs` (`enter_submits_once`,
`prompt_enter_submits_once`).

### Theme (`ui/theme.rs`)

`Palette::for_mode(editing)` provides text, keyword, match-background
(`match_bg`), current-hit background (`match_current_bg`), and background
colours for each mode. Edit mode is visually distinct: a tinted
editor background, a 2px accent border (`accent()`), and the `EDITING` status
label. Read-only mode uses a 1px muted border and `READ-ONLY`.

## Error handling

Errors are typed with `thiserror` and bubble up by layer:

- `EncryptionError` — format and crypto failures.
- `StorageError` — `Encryption(EncryptionError)`, `Io { path, source }`,
  `NotUtf8`.
- `PathError` — the path is not a `.pdpw` file.
- `LockError` — the path is already open, or the registry is poisoned.
- `AppError` — transparent wrappers over `StorageError`, `LockError`, and
  `PathError` for errors surfaced to the user as messages.

In the UI, errors from unlock are shown inline in the passphrase prompt; errors
from save appear in the status bar (`save failed: …`); errors from changing the
passphrase (wrong old passphrase, mismatch, save failure) appear inline in the
change-passphrase dialog.

## Portability

- **Platforms.** The crate is developed and tested on Linux and is `cargo
  check`-ed (all targets) for `x86_64-pc-windows-gnu` and
  `x86_64-apple-darwin`. No crate code is `cfg(windows)`/`cfg(target_os =
  "macos")`-specific except the home-directory lookup (`user_home()`); the only
  `cfg(unix)` code is the `0o600`/`0o700` permission setting (`set_permissions`
  with `PermissionsExt`), which is skipped on Windows.
- **GUI features.** eframe is built with `default-features = false` and only
  `glow`, `default_fonts`, `x11`, `wayland` enabled. `x11`/`wayland` are inert
  on Windows and macOS (winit gates those backends on Linux/BSD). Because
  eframe's defaults also turn on `winit/default`, pdpw adds a Linux/BSD-only
  `winit` dependency enabling `wayland-csd-adwaita` (client-side decorations
  when the Wayland compositor draws none) and `wayland-dlopen` (load
  libwayland at runtime).
- **Paths.** `StorePath` accepts both `/` and `\` separators (Rust's `Path`),
  drive letters, and UNC paths on Windows. `display_path()` makes relative
  paths absolute against the working directory; the lock identity uses
  `fs::canonicalize` when the file exists and falls back to
  `current_dir().join(path)`.
- **Atomic save.** `fs::rename` over an existing file replaces it on Unix
  (`rename(2)`) and on Windows (`MoveFileExW` with `REPLACE_EXISTING`). On
  Windows a rename can fail while another process (an antivirus scanner, an
  editor) holds the target open; the save then reports the i/o error and the
  temporary file is removed.
- **Clipboard.** `arboard` uses the platform clipboard: X11/Wayland on Linux,
  NSPasteboard on macOS, the Win32 clipboard on Windows. `clear_clipboard` is
  best-effort on all of them.
- **Shortcuts.** `Modifiers::command` is Ctrl on Windows/Linux and Cmd on macOS.
- **Tests.** Tests that create files use `std::env::temp_dir()` and never hard
  code `/tmp`; path assertions are `ends_with("default.pdpw")` or
  `is_absolute()`.

## Testing

- `encryption/tests.rs` — round-trip, empty plaintext, non-determinism, generic
  wrong-passphrase error, tamper detection on every header and ciphertext byte,
  bad magic, unknown version/algorithms, truncation at every length, trailing
  bytes, redacted `Key` debug output.
- `storage::lock` and `storage::path` — lock identity and release, path
  validation, and the default-store search order (`pick_default_store`:
  home store, then CWD store, else home store; no home → CWD only).
- `storage/mod.rs` — writing into a missing `~/.pdpw` creates the directory
  with mode `0700`.
- `app/scrub.rs` — `scrub()` empties the document text and search needle while
  the store stays open and the lock is still held.
- `cleanup.rs` — `--skip-clipboard-cleanup` skips the clipboard clear.
- `cli/mod.rs` — the flag parses and defaults to off; an explicit file is
  validated, the absent-file path resolves to one of the default candidates.
- `app/tests.rs` — state-machine tests without egui: create-and-unlock read-only,
  wrong passphrase re-prompt, edit/save round trip, undo/redo only in edit mode,
  double-open refusal and lock release, unlock progress before opening, legacy
  file conversion on save, and changing the passphrase (wrong old passphrase
  rejected, rejected while the document is dirty, old no longer unlocks after a
  change).
- `search.rs` — `find_ranges`: all matches case-insensitively, empty needle,
  non-ASCII offsets map back to the original bytes.
- `app/tests.rs` (search) — stepping through hits with wraparound, the
  one-shot selection being handed out once, no hits selects nothing, a new
  needle resets the hit index.
- `ui/highlight.rs` and `ui/editor.rs` — keyword matching, word boundaries,
  case-insensitive and non-ASCII search, span merging, full coverage of the
  layout job.
- `ui/editor/tests.rs` — frame-driven egui tests: a byte range passed in
  `EditorStyle.select` moves the caret to it, on a later line, and converts
  bytes to characters for non-ASCII text.
- `ui/view/tests.rs` — frame-driven egui tests of the whole view: stepping
  selects hits and moves the caret, stepping scrolls the hit into view and back
  (the scroll offset settles over frames), and typing in the Find field selects
  and steps hits (`Enter` next, `Shift+Enter` previous and wraps, `Enter` with
  no focus does nothing), that `Ctrl+F` focuses the Find field so typing goes
  to the search, and that the window title command carries the crate version
  while the status bar draws the absolute store path.
- `app/tests.rs` — `display_path` makes a relative store path absolute.
- `ui/passphrase/tests.rs` — frame-driven egui tests: Enter submits the
  change-passphrase dialog and the unlock prompt exactly once.

Run everything with `cargo test --workspace`.
