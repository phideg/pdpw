# pdpw

A very simple password store, that basically reads and writes an encrypted
textfile containing whatever you did put there. The `*.pdpw` files encrypted
using post-quantum cryptography.

pdpw files are encrypted with a hybrid X25519 + ML-KEM-768 key exchange and
ChaCha20-Poly1305, with the passphrase stretched by Argon2id. The passphrase is
the only secret; there is no key file to keep alongside the store.

![screenshot](screenshot.png)

## Features

- **Single encrypted file.** One `.pdpw` file holds everything. Nothing is
  written in plaintext.
- **Post-quantum hybrid encryption.** X25519 and ML-KEM-768 both contribute to
  the key, so an attacker must break both to recover it.
- **Authenticated format.** A wrong passphrase and a tampered file produce the
  same generic error; every header byte is authenticated.
- **Atomic saves.** Ciphertext is written to an exclusively created sibling
  temporary file, synced, and renamed over the store. First-time creation
  uses a no-clobber hard link and requires filesystem hard-link support.
  Store paths whose final component is a symlink are rejected.
- **Read-only by default.** The editor opens in read-only mode; edits require
  an explicit mode switch. Edit mode is visually distinct (tinted background,
  accent border, `EDITING` status label).
- **Undo / redo** for edit mode.
- **Change the passphrase** from edit mode: the new passphrase must be
  confirmed and the current one supplied; the store is re-encrypted and
  rewritten immediately.
- **Unsaved-changes confirmation** on quit, with save, discard and cancel.
- **Unsaved-changes indicator** in the status bar (`UNSAVED CHANGES`); the
  status bar also shows the full path of the open store file, and the window
  title shows the pdpw version.
- **Keyword highlighting** and **incremental find** that highlights matches,
  moves the cursor to the hit, and steps through hits with `Enter`/`Shift+Enter`
  or `Next`/`Prev`.
- **In-memory secret hygiene.** The passphrase and derived key material are
  zeroized on drop; the editor buffer and undo history are wiped on exit. The
  OS clipboard is cleared when pdpw closes unless you pass
  `--skip-clipboard-cleanup`.
- **Single instance per file.** The same store cannot be opened twice in one
  process.

## Installation

```shell
cargo install --path .
```

This requires a Rust stable toolchain, installed as described
[here](https://www.rust-lang.org/tools/install).

pdpw builds and runs on **Linux/Unix**, **macOS** and **Windows** (the GUI is
eframe/egui with the `glow` OpenGL backend; on Linux both X11 and Wayland are
supported). Store files are portable between platforms — the format has no
platform-specific parts. The clipboard (used for `--skip-clipboard-cleanup`
opt-out and clearing on exit) goes through `arboard`, which uses the system
clipboard API on each platform: X11/Wayland on Linux, NSPasteboard on
macOS, and the Win32 clipboard on Windows.

The crate and the binary are both called `pdpw`.

## Usage

```text
pdpw [OPTIONS] [FILE]

Options:
      --skip-clipboard-cleanup  Do not clear the OS clipboard on exit
```

- `FILE` — the `.pdpw` file to open. It must end in `.pdpw`. Files written by
  older pdpw versions (the `age` passphrase format) are detected and opened
  automatically; they are converted to the current format on the next save.
- With no argument, pdpw looks for the default store in this order:
  1. `~/.pdpw/default.pdpw` (in your home directory: `$HOME` on Unix,
     `%USERPROFILE%` on Windows),
  2. `./default.pdpw` in the current working directory.

  If neither exists, `~/.pdpw/default.pdpw` is used as the default and asked
  about before it is created (and `~/.pdpw` with it; on Unix the directory
  gets mode `0700`).
- On exit pdpw wipes the plaintext it holds in memory and clears the OS
  clipboard, so a copied password cannot be pasted later by someone else. Pass
  `--skip-clipboard-cleanup` to opt out of the clipboard clear (e.g. if you
  copy passwords and paste them elsewhere after closing pdpw).

If the file does not exist, pdpw first asks whether a new store file should be
created (Cancel quits without writing anything). After confirming, pdpw asks
for a passphrase and creates an empty store encrypted with that passphrase. If it exists, the passphrase must decrypt
it; a wrong passphrase re-prompts with a generic error. Cancelling the passphrase
prompt quits.

### Shortcuts

`Ctrl` is the platform command modifier (`Cmd` on macOS).

| Keys | Action |
| --- | --- |
| `Ctrl+E` | Toggle between read-only and edit mode |
| `Esc` | Leave edit mode (when editing); quit (when read-only) |
| `Ctrl+S` | Save the store (re-encrypts and writes it) |
| `Ctrl+Z` | Undo (edit mode) |
| `Ctrl+Shift+Z` / `Ctrl+Y` | Redo (edit mode) |
| `Ctrl+F` | Move the cursor into the Find field |
| `Ctrl+Q` | Quit |
| `Enter` | Submit the passphrase prompt; step to the next hit in the Find field |
| `Shift+Enter` | Step to the previous hit in the Find field |

Search is a `Find:` field in the toolbar; `Ctrl+F` puts the cursor into it.
Typing highlights every match in the editor and moves the cursor to (and
scrolls to) the first hit. `Enter` or the
`Next` button steps to the following hit, `Shift+Enter` or `Prev` steps back;
stepping wraps around, and the hit you are on is highlighted more strongly than
the rest. The counter next to the buttons shows `n/total`.

In edit mode the toolbar also has a `Change passphrase…` button. The dialog asks
for the current passphrase, the new passphrase, and a repeat of the new one; a
wrong current passphrase or mismatched repeat shows an inline error and nothing
is written. On success the store is re-encrypted with the new passphrase and
saved immediately. The button is disabled while the document has unsaved
changes (`UNSAVED CHANGES` in the status bar): save first, so that changing the
passphrase never silently saves pending edits.

## Gnome desktop integration

Add the following line to `/etc/mime.types`:

```text
application/pdpw                                pdpw
```

Copy `pdpw_icon.svg` from this repository to `/usr/share/icons`.

Next, create a `pdpw.desktop` file in `~/.local/share/applications`, or in
`/usr/share/applications` to configure pdpw for all users:

```text
[Desktop Entry]
Type=Application
Name=PD Password
Comment=Encrypted File as Password Manager
Icon=/usr/share/icons/pdpw_icon.svg
Exec=pdpw %F
Terminal=false
Categories=Utility;TextEditor
```

## Security notes

- The passphrase is held in memory (zeroized on drop) while the store is open,
  so saves do not re-prompt.
- On exit the document text, search needle, and undo history are wiped. Because
  a custom global allocator cannot be registered without `unsafe` (forbidden
  crate-wide), wiped memory is not guaranteed to be overwritten, and copies
  may survive in freed memory or swap. `zeroize` is best-effort in this sense.
- Store locks are advisory, cross-process locks on a persistent sibling
  `.pdpw.lock` file; all pdpw instances must cooperate. Lock files are not
  removed, because unlinking can break lock identity. The OS releases locks
  when a process exits.
- Path checks and later storage operations are still separate operations.
  Safe standard Rust does not provide portable directory-relative `openat`
  semantics, so hostile concurrent replacement of parent directories or a
  store entry is not fully prevented. Final-component symlinks are rejected
  by storage checks, but this is not a race-free guarantee.
- An attacker who knows the passphrase can decrypt the file. There is no
  protection against a compromised endpoint (keylogger, memory scraper) or
  against metadata such as file size and modification time.

See [architecture.md](architecture.md) for the file format, key schedule, and
threat model in detail.

## Development

```shell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
```

CI runs the same steps on every pull request. `#![forbid(unsafe_code)]` is set
crate-wide; clippy runs with `all` and `pedantic` lints denied, and rustc
warnings are denied in `Cargo.toml`, so any warning fails the build.

## License

MIT OR Apache-2.0. See [LICENSE](LICENSE).
