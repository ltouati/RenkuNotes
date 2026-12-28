# Notes (`RenkuNotes`)

Native Markdown & BFS-indexed Notes application for RenkuOS, built with Rust and `renku-gpui`.

## Features

- **Plain Markdown storage (`~/Notes`)**: Every note is a portable `.md` file organized into top-level folders with recoverable `.Trash` soft-delete and restore.
- **Native Haiku BFS indexing**: Automatically syncs `BEOS:TYPE` (`text/markdown`), `NOTE:title`, `NOTE:tags`, and `NOTE:pinned` attributes for Haiku Tracker and Spotlight queries.
- **3-pane desktop layout**: Collapsible Library / Folders / `#Tags` sidebar, searchable Note List, and **Edit / Split / Preview** workspace (`Alt+1` / `Alt+2` / `Alt+3`).
- **Interactive Preview**: Live clickable checklists (`- [ ]` ↔ `- [x]`), fenced code blocks with one-click Copy, inline `#tag` filter pills, and crisp Light & Dark themes.
- **Smart Markdown Editor**: Multi-step undo/redo, automatic list & checklist continuation on Enter, indentation (`Tab` / `Shift+Tab`), and formatting shortcuts (`Alt+B`, `Alt+I`, `Alt+K`, `Alt+H`, `Alt+L`).
- **Native Menu Bar, Printing & Export**: 4-menu Haiku `BMenuBar` (`File | Edit | Format | View`), `Open Recent`, standalone `.md` file opening, HTML5 (with CSP) & Markdown export, and native `Page Setup…` / `Print…` (`Alt+P`).
- **Localized**: Ships with synchronized `.catkeys` catalogs in `en`, `fr`, `de`, `es`, and `ja`.

## Building & Testing

```bash
# Host unit tests & Clippy
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
python3 scripts/embed-rdef.py --self-test
```

## License

MIT — see [LICENSE](LICENSE).
