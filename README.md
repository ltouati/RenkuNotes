# RenkuNotes

[![CI](https://github.com/ltouati/RenkuNotes/actions/workflows/ci.yml/badge.svg)](https://github.com/ltouati/RenkuNotes/actions/workflows/ci.yml)

A fast, native Markdown notes app for RenkuOS that stores your notes as plain `.md` files.

![RenkuNotes split view in Light Mode (French)](docs/screenshots/notes-split-light-fr.png)

| Preview Mode (Dark) | Safe Empty Trash Confirmation |
| :---: | :---: |
| ![Preview Mode Dark](docs/screenshots/notes-preview-dark.png) | ![Empty Trash Confirmation](docs/screenshots/notes-empty-trash.png) |

## What it does

- **Live Edit, Split, and Preview views**: Write Markdown on the left and see formatted output on the right (`Alt+1` / `Alt+2` / `Alt+3`) with clickable checklists, one-click code block copy, and helpful tooltips on every formatting button.
- **Plain Markdown files you own**: Every note lives as a standard `.md` file in `~/Notes`, automatically searchable from Tracker and Spotlight and easy to sync or back up.
- **Effortless organization**: Group notes into folders, filter by inline `#tags`, pin important notes to the top, and search instantly across titles and content.
- **Recoverable Trash with safe defaults**: Deleted notes move to Trash for one-click restore, and **Empty Trash** defaults to **Cancel** so an accidental `Enter` never wipes your notes.
- **Responsive, power-friendly editor**: Blinking text cursor, multi-step undo/redo, automatic list and checklist continuation, native menu bar, HTML/Markdown export, built-in printing (`Alt+P`), and 0 Hz idle power usage.
- **Matches your system**: Automatically follows Light and Dark appearance and includes 5 built-in languages (English, French, German, Spanish, and Japanese).

## Quick Start

Install from RenkuOS packages:

```sh
pkgman install renku_notes
```

- **Open Notes**: Launch **Deskbar → Applications → Notes**, double-click any `.md` file in Tracker, or run `renku-notes`.

### Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Alt+N` / `Alt+Shift+N` | New note / New folder |
| `Alt+O` / `Alt+S` | Open `.md` file / Save now |
| `Alt+1` / `Alt+2` / `Alt+3` | Switch to Edit, Split, or Preview mode |
| `Alt+F` | Focus search |
| `Alt+B` / `Alt+I` / `Alt+K` | Bold, italic, or inline code |
| `Alt+H` / `Alt+L` | Heading or checklist item |
| `Alt+Z` / `Alt+Y` | Undo / Redo |
| `Alt+P` | Print note |
| `Alt+Backspace` | Move note to Trash |
| `Alt+Q` | Quit |

<details>
<summary><strong>Command-Line Options</strong></summary>

```sh
renku-notes [file.md]                    # Open Notes (or a standalone Markdown file)
renku-notes --vault <dir>                # Use a custom notes directory (default: ~/Notes)
renku-notes --file <path>                # Open a specific Markdown file
renku-notes --view <edit|split|preview>  # Start in Edit, Split, or Preview mode
renku-notes --export-html <out.html>     # Headlessly export --file as HTML5
renku-notes --export-md <out.md>         # Headlessly export --file as Markdown
renku-notes --dark | --light             # Force Dark or Light theme
renku-notes --locale <en|fr|de|es|ja>    # Override UI locale
renku-notes --headless-frames <N>        # Render N software headless frames and exit (1..=300)
renku-notes --e2e-actions <path>         # Run scripted E2E GUI actions from file
renku-notes --help                       # Show usage
```

</details>

<details>
<summary><strong>Building from Source</strong></summary>

```sh
# Host unit tests, lint & resource check (Linux)
cargo test --locked --target x86_64-unknown-linux-gnu
cargo clippy --locked --target x86_64-unknown-linux-gnu --all-targets -- -D warnings
python3 scripts/embed-rdef.py --self-test

# Cross-compile & package .hpkg for RenkuOS x86_64
cargo build --locked -Z build-std=std,panic_unwind --release --target x86_64-unknown-haiku
VERSION=0.1.0 ./scripts/build-hpkg.sh
```

</details>

<details>
<summary><strong>Architecture &amp; Privacy</strong></summary>

- **Pure safe Rust (`#![forbid(unsafe_code)]`)**: Modular layout separating Markdown parsing (`src/markdown.rs`), text editing (`src/editor.rs`), atomic vault storage (`src/storage.rs`), native Haiku menus (`src/menus.rs`), printing (`src/print_doc.rs`), and GPUI views (`src/ui.rs`).
- **Native BFS indexing & offline privacy**: Notes are stored locally in `~/Notes` (with recoverable `.Trash`) and tagged with Haiku BFS attributes (`BEOS:TYPE`, `NOTE:title`, `NOTE:tags`, `NOTE:pinned`) for local Tracker and Spotlight queries. No network access, telemetry, or cloud sync is performed.
- **Safe exports & 0 Hz idle**: HTML5 export includes a strict Content-Security-Policy header and escapes raw HTML. The editor's cursor timer disarms automatically when unfocused, selecting, or read-only so idle CPU stays at 0 Hz.
- **Localization**: Embeds all 5 `.catkeys` catalogs (`en`, `fr`, `de`, `es`, `ja`) with disk overlay support via `renku_kit::detect_system_locale`.

</details>

## License

MIT — see [LICENSE](LICENSE).
