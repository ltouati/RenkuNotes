// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, ClipboardItem, Context, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Render, ScrollDelta, ScrollEvent, ShapedLine, SharedString,
    StatefulInteractiveElement, Styled, TextRun, Window, div, px, rgb, rgba,
};
use renku_kit::animation::{Motion, RenkuAnimateExt};
use renku_kit::{
    CaretBlinkState, DialogAction, DialogSpec, HaikuTheme, MenuBarState, MenuItem, ScrollBarState,
    format_localized_single_pass, menu_dropdown_width, renku_dialog_modal_animated,
    renku_menu_bar_backdrop, renku_menu_bar_height, renku_menu_bar_with_submenus,
    renku_popup_menu_items, renku_tooltip, renku_vertical_scrollbar, user_home_dir,
};
use renku_notes::e2e::{E2eAction, read_e2e_actions_bounded, write_e2e_marker};
use renku_notes::editor::{EditorBuffer, VisualRow, wrap_line_visual_rows};
use renku_notes::i18n::Catalog;
use renku_notes::markdown::{
    MdBlock, MdSpan, block_plain_text, is_safe_link_url, parse_markdown, render_markdown_to_html,
    toggle_checklist_line,
};
use renku_notes::menus::{NotesCmd, NotesMenuState, build_notes_menus};
use renku_notes::model::{
    FolderFilter, NoteMeta, extract_inline_tags, extract_title_and_snippet, format_epoch_short,
    is_unsafe_display_char, safe_ui_scale, sanitize_display_text, sanitize_folder_name,
    sanitize_multiline_text, slugify_filename,
};
use renku_notes::print_doc::{MAX_PRINT_PAGES, PrintDocument};
use renku_notes::recent::RecentNotes;
use renku_notes::storage::{
    VaultSnapshot, create_folder, create_note, empty_trash, export_note_html,
    export_note_markdown, is_regular_file_nofollow, load_external_note, move_note_to_trash,
    read_note_content, restore_note_from_trash, save_note, scan_vault, set_note_pinned,
};
use renku_window::print::{PrintJob, print_page_setup};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const AUTO_SAVE_DELAY_MS: u64 = 750;
const MAX_CLIPBOARD_PASTE_BYTES: usize = 512 * 1024;
const MAX_CLIPBOARD_HTML_BYTES: usize = 4 * 1024 * 1024;
const MAX_PREVIEW_SPANS_PER_BLOCK: usize = 256;
const MAX_PREVIEW_CODE_LINES: usize = 200;

enum VaultJob {
    Save {
        path: PathBuf,
        content: String,
        pinned: bool,
        reply: mpsc::SyncSender<Result<(), String>>,
    },
    SetPinned {
        vault: PathBuf,
        path: PathBuf,
        pinned: bool,
        reply: mpsc::SyncSender<Result<(), String>>,
    },
    SaveRecent(RecentNotes),
    Flush(mpsc::SyncSender<()>),
}

fn spawn_vault_worker() -> mpsc::Sender<VaultJob> {
    let (tx, rx) = mpsc::channel::<VaultJob>();
    let _ = std::thread::Builder::new()
        .name("renku-notes-io".to_string())
        .spawn(move || {
            while let Ok(job) = rx.recv() {
                match job {
                    VaultJob::Save {
                        path,
                        content,
                        pinned,
                        reply,
                    } => {
                        let _ = reply.send(save_note(&path, &content, pinned));
                    }
                    VaultJob::SetPinned {
                        vault,
                        path,
                        pinned,
                        reply,
                    } => {
                        let _ = reply.send(set_note_pinned(&vault, &path, pinned));
                    }
                    VaultJob::SaveRecent(recent) => {
                        recent.save_default();
                    }
                    VaultJob::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
    tx
}
fn build_welcome_note(catalog: &Catalog) -> String {
    format!(
        "\
# {title}

{intro}

## {chk_heading}

- [x] {chk1}
- [ ] {chk2}
- [ ] {chk3}
- [ ] {chk4}

## {code_heading}

```rust
fn main() {{
    println!(\"Hello from RenkuOS Notes!\");
}}
```

> {tip}

#welcome #renku
",
        title = catalog.tr("WelcomeTitle"),
        intro = catalog.tr("WelcomeIntro"),
        chk_heading = catalog.tr("WelcomeChecklistHeading"),
        chk1 = catalog.tr("WelcomeCheck1"),
        chk2 = catalog.tr("WelcomeCheck2"),
        chk3 = catalog.tr("WelcomeCheck3"),
        chk4 = catalog.tr("WelcomeCheck4"),
        code_heading = catalog.tr("WelcomeCodeHeading"),
        tip = catalog.tr("WelcomeTip"),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaretTarget {
    NewFolder,
    Search,
    Editor,
}

struct NotesTooltip {
    theme: HaikuTheme,
    text: String,
}

impl Render for NotesTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        renku_tooltip(&self.theme, self.text.clone())
    }
}

#[derive(Debug, Clone)]
pub struct NotesLaunchConfig {
    pub vault_dir: PathBuf,
    pub initial_file: Option<PathBuf>,
    pub initial_view: ViewMode,
    pub e2e_actions_path: Option<PathBuf>,
    pub headless: bool,
}

#[derive(Debug, Clone)]
struct NewFolderDialog {
    name: String,
    error: Option<String>,
    selected_all: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragTarget {
    Sidebar,
    List,
    Editor,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContextMenuTarget {
    Editor,
    Preview,
    NoteCard,
}

#[derive(Debug, Clone, Copy)]
struct ContextMenuState {
    x: f32,
    y: f32,
    target: ContextMenuTarget,
}

#[derive(Debug, Clone, Copy)]
struct NotesPalette {
    bg: u32,
    sidebar_bg: u32,
    list_bg: u32,
    toolbar_bg: u32,
    surface: u32,
    selected_bg: u32,
    input_bg: u32,
    border: u32,
    text: u32,
    muted: u32,
    accent: u32,
    accent_soft: u32,
    tag_fg: u32,
    tag_bg: u32,
    code_bg: u32,
    code_fg: u32,
    inline_code_bg: u32,
    active_line_bg: u32,
    danger: u32,
    ok: u32,
    trash_banner_bg: u32,
}

pub struct NotesView {
    focus_handle: FocusHandle,
    theme: HaikuTheme,
    catalog: Catalog,
    vault_dir: PathBuf,
    notes: Vec<NoteMeta>,
    folders: Vec<String>,
    tags: Vec<(String, usize)>,
    filter: FolderFilter,
    search_query: String,
    search_focused: bool,
    search_selected_all: bool,
    view_mode: ViewMode,
    show_sidebar: bool,
    active_note: Option<NoteMeta>,
    editor: EditorBuffer,
    recent_notes: RecentNotes,
    menu_bar: MenuBarState,
    open_submenu: Option<usize>,
    context_menu: Option<ContextMenuState>,
    new_folder_dialog: Option<NewFolderDialog>,
    confirm_empty_trash: bool,
    caret_blink: CaretBlinkState,
    status_toast: Option<(String, Instant)>,
    last_opened_link: Option<String>,
    headless: bool,
    sidebar_scroll: ScrollBarState,
    list_scroll: ScrollBarState,
    editor_scroll: ScrollBarState,
    preview_scroll: ScrollBarState,
    active_drag: Option<(DragTarget, f32)>,
    editor_selecting: bool,
    editor_visual_rows: Vec<VisualRow>,
    editor_visual_rev: u64,
    editor_visual_cols: usize,
    editor_visible_shapes: Vec<(VisualRow, ShapedLine)>,
    editor_text_origin_x: f32,
    editor_body_origin_y: f32,
    editor_row_h: f32,
    pending_scroll_to_cursor: bool,
    selected_preview_block: Option<usize>,
    save_seq: u64,
    note_gen: u64,
    saving_in_flight: usize,
    cached_preview_rev: u64,
    cached_preview_blocks: Arc<Vec<MdBlock>>,
    cached_word_counts: (Option<u64>, usize, usize),
    io_tx: mpsc::Sender<VaultJob>,
    print_settings: Option<Vec<u8>>,
    printing: bool,
    exporting: bool,
    active_filepanel: bool,
    cancel_print: Arc<AtomicBool>,
}

use renku_notes::model::ViewMode;

impl Drop for NotesView {
    fn drop(&mut self) {
        self.cancel_print.store(true, Ordering::SeqCst);
        let _ = self.flush_active_save_sync();
    }
}

impl Focusable for NotesView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl NotesView {
    pub fn new(
        theme: HaikuTheme,
        catalog: Catalog,
        config: NotesLaunchConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let recent_notes = RecentNotes::load_default();
        let mut view = Self {
            focus_handle,
            theme,
            catalog,
            vault_dir: config.vault_dir,
            notes: Vec::new(),
            folders: Vec::new(),
            tags: Vec::new(),
            filter: FolderFilter::AllNotes,
            search_query: String::new(),
            search_focused: false,
            search_selected_all: false,
            view_mode: config.initial_view,
            show_sidebar: true,
            active_note: None,
            editor: EditorBuffer::new(""),
            recent_notes,
            menu_bar: MenuBarState::new(Vec::new()),
            open_submenu: None,
            context_menu: None,
            new_folder_dialog: None,
            confirm_empty_trash: false,
            caret_blink: CaretBlinkState::new(),
            status_toast: None,
            last_opened_link: None,
            headless: config.headless,
            sidebar_scroll: ScrollBarState::new(),
            list_scroll: ScrollBarState::new(),
            editor_scroll: ScrollBarState::new(),
            preview_scroll: ScrollBarState::new(),
            active_drag: None,
            editor_selecting: false,
            editor_visual_rows: Vec::new(),
            editor_visual_rev: 0,
            editor_visual_cols: 0,
            editor_visible_shapes: Vec::new(),
            editor_text_origin_x: 0.0,
            editor_body_origin_y: 0.0,
            editor_row_h: 22.0,
            pending_scroll_to_cursor: false,
            selected_preview_block: None,
            save_seq: 0,
            note_gen: 1,
            saving_in_flight: 0,
            cached_preview_rev: 0,
            cached_preview_blocks: Arc::new(Vec::new()),
            cached_word_counts: (None, 0, 0),
            io_tx: spawn_vault_worker(),
            print_settings: None,
            printing: false,
            exporting: false,
            active_filepanel: false,
            cancel_print: Arc::new(AtomicBool::new(false)),
        };

        view.reload_vault_sync();

        if let Some(file_path) = config.initial_file {
            view.open_external_or_vault_file(file_path, cx);
        } else {
            if view.notes.is_empty() {
                let welcome = build_welcome_note(&view.catalog);
                if let Ok(created) = create_note(&view.vault_dir, None, &welcome) {
                    view.reload_vault_sync();
                    view.select_note_by_path(&created, cx);
                }
            }
            if view.active_note.is_none()
                && let Some(first) = view.notes.iter().find(|n| !n.in_trash).cloned()
            {
                view.open_note_meta(first, cx);
            }
        }

        if let Some(script_path) = config.e2e_actions_path
            && let Ok(steps) = read_e2e_actions_bounded(&script_path)
        {
            let win_handle = window.window_handle();
            cx.spawn(async move |this, cx| {
                for step in steps {
                    match step {
                        E2eAction::SleepMs(ms) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(ms))
                                .await;
                        }
                        other => {
                            let ok = cx
                                .update_window(win_handle, |_, window, cx| {
                                    this.update(cx, |v, cx| v.run_e2e_action(other, window, cx))
                                })
                                .is_ok();
                            if !ok {
                                break;
                            }
                        }
                    }
                }
            })
            .detach();
        }

        view
    }

    fn ui_scale(&self) -> f32 {
        safe_ui_scale(self.theme.plain_font_size)
    }

    fn colors(&self) -> NotesPalette {
        if self.theme.is_dark() {
            NotesPalette {
                bg: 0x1A1C20,
                sidebar_bg: 0x16181C,
                list_bg: 0x1D2026,
                toolbar_bg: 0x22252B,
                surface: 0x292D36,
                selected_bg: 0x3A2E1C,
                input_bg: 0x14161A,
                border: 0x323742,
                text: 0xEEF1F6,
                muted: 0x98A0AE,
                accent: 0xE89B35,
                accent_soft: 0x3A2C16,
                tag_fg: 0x7EB3FF,
                tag_bg: 0x1E2C42,
                code_bg: 0x121418,
                code_fg: 0xE5E9F0,
                inline_code_bg: 0x2A2F3A,
                active_line_bg: 0x242832,
                danger: 0xE0525E,
                ok: 0x38C172,
                trash_banner_bg: 0x3B2326,
            }
        } else {
            NotesPalette {
                bg: 0xFFFFFF,
                sidebar_bg: 0xF3F4F6,
                list_bg: 0xFAFAFB,
                toolbar_bg: 0xF6F7F9,
                surface: 0xEAEDF2,
                selected_bg: 0xFFF3DE,
                input_bg: 0xFFFFFF,
                border: 0xDCDFE6,
                text: 0x1C1E21,
                muted: 0x5E6570,
                accent: 0xD98218,
                accent_soft: 0xFDEED6,
                tag_fg: 0x1E65CC,
                tag_bg: 0xE8F0FE,
                code_bg: 0x1E2128,
                code_fg: 0xECEFF4,
                inline_code_bg: 0xECEFF4,
                active_line_bg: 0xF5F7FA,
                danger: 0xC93644,
                ok: 0x228B4E,
                trash_banner_bg: 0xFCECEE,
            }
        }
    }

    fn set_toast(&mut self, msg: String) {
        let clean = sanitize_display_text(&msg);
        self.status_toast = Some((clean, Instant::now()));
    }

    fn set_toast_auto_clear(&mut self, msg: String, cx: &mut Context<Self>) {
        self.set_toast(msg);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(4))
                .await;
            let _ = this.update(cx, |_view, cx| {
                cx.notify();
            });
        })
        .detach();
    }

    fn reload_vault_sync(&mut self) {
        if let Ok(VaultSnapshot {
            notes,
            folders,
            tags,
        }) = scan_vault(&self.vault_dir)
        {
            self.notes = notes;
            self.folders = folders;
            self.tags = tags;
        }
    }

    fn reload_vault_async(&mut self, cx: &mut Context<Self>) {
        let vault = self.vault_dir.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { scan_vault(&vault) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Ok(VaultSnapshot {
                    notes,
                    folders,
                    tags,
                }) = res
                {
                    view.notes = notes;
                    view.folders = folders;
                    view.tags = tags;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn filtered_notes(&self) -> Vec<NoteMeta> {
        let q = self.search_query.trim().to_lowercase();
        self.notes
            .iter()
            .filter(|n| n.matches_filter(&self.filter, &q))
            .cloned()
            .collect()
    }

    fn active_is_editable(&self) -> bool {
        self.active_note.as_ref().is_some_and(|n| !n.in_trash)
    }

    fn record_recent(&mut self, path: PathBuf) {
        self.recent_notes.record(path);
        let _ = self
            .io_tx
            .send(VaultJob::SaveRecent(self.recent_notes.clone()));
    }

    fn drain_io_queue(&self) {
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        if self.io_tx.send(VaultJob::Flush(done_tx)).is_ok() {
            let _ = done_rx.recv_timeout(Duration::from_secs(3));
        }
    }

    fn flush_active_save_sync(&mut self) -> Result<(), String> {
        if !self.editor.dirty {
            self.drain_io_queue();
            return Ok(());
        }
        let Some((path, pinned, in_trash)) = self
            .active_note
            .as_ref()
            .map(|n| (n.path.clone(), n.pinned, n.in_trash))
        else {
            self.drain_io_queue();
            return Ok(());
        };
        if in_trash {
            self.drain_io_queue();
            return Ok(());
        }
        let content = self.editor.text();
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        if self
            .io_tx
            .send(VaultJob::Save {
                path: path.clone(),
                content: content.clone(),
                pinned,
                reply: reply_tx,
            })
            .is_err()
        {
            // Worker already stopped during shutdown; fall back to direct atomic save.
            save_note(&path, &content, pinned)?;
        } else {
            match reply_rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(e),
                Err(_) => return Err("save timed out".to_string()),
            }
        }
        self.editor.dirty = false;
        self.update_local_meta_after_save(&path, &content);
        Ok(())
    }

    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        if !self.active_is_editable() {
            return;
        }
        self.save_seq = self.save_seq.wrapping_add(1);
        let seq = self.save_seq;
        let gen_id = self.note_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(AUTO_SAVE_DELAY_MS))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.note_gen == gen_id && view.save_seq == seq && view.editor.dirty {
                    view.save_active_async(false, cx);
                }
            });
        })
        .detach();
    }

    fn save_active_async(&mut self, show_toast: bool, cx: &mut Context<Self>) {
        let Some(note) = self.active_note.clone() else {
            return;
        };
        if note.in_trash {
            return;
        }
        let content = self.editor.text();
        let path = note.path.clone();
        let pinned = note.pinned;
        let saved_seq = self.save_seq;
        let saved_gen = self.note_gen;
        let ok_msg = self.catalog.tr("Saved").to_string();
        let fail_prefix = self.catalog.tr("Save failed").to_string();
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        if self
            .io_tx
            .send(VaultJob::Save {
                path: path.clone(),
                content: content.clone(),
                pinned,
                reply: reply_tx,
            })
            .is_err()
        {
            return;
        }
        self.saving_in_flight = self.saving_in_flight.saturating_add(1);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reply_rx
                        .recv()
                        .unwrap_or_else(|_| Err("save worker stopped".to_string()))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.saving_in_flight = view.saving_in_flight.saturating_sub(1);
                match res {
                    Ok(()) => {
                        if view.note_gen == saved_gen && view.save_seq == saved_seq {
                            view.editor.dirty = false;
                        }
                        view.update_local_meta_after_save(&path, &content);
                        if show_toast {
                            view.set_toast_auto_clear(ok_msg, cx);
                        }
                    }
                    Err(e) => {
                        view.set_toast_auto_clear(format!("{fail_prefix}: {e}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_local_meta_after_save(&mut self, path: &Path, content: &str) {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled Note");
        let (title, snippet, word_count) = extract_title_and_snippet(content, stem);
        let tags = extract_inline_tags(content);
        let now_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        if let Some(active) = self.active_note.as_mut()
            && active.path == path
        {
            active.title = title.clone();
            active.snippet = snippet.clone();
            active.tags = tags.clone();
            active.word_count = word_count;
            active.modified_epoch = now_epoch;
        }
        if let Some(entry) = self.notes.iter_mut().find(|n| n.path == path) {
            entry.title = title;
            entry.snippet = snippet;
            entry.tags = tags;
            entry.word_count = word_count;
            entry.modified_epoch = now_epoch;
            self.recompute_tag_counts();
        }
    }

    fn recompute_tag_counts(&mut self) {
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for n in &self.notes {
            if !n.in_trash {
                for t in &n.tags {
                    *counts.entry(t.clone()).or_insert(0) += 1;
                }
            }
        }
        let mut tags: Vec<(String, usize)> = counts.into_iter().collect();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        self.tags = tags;
    }

    fn select_note_by_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(meta) = self.notes.iter().find(|n| n.path == path).cloned() {
            self.open_note_meta(meta, cx);
        }
    }

    fn clear_transient_state(&mut self) {
        self.context_menu = None;
        self.editor_selecting = false;
        self.selected_preview_block = None;
        self.editor_visible_shapes.clear();
        self.pending_scroll_to_cursor = false;
    }

    fn open_note_meta(&mut self, meta: NoteMeta, cx: &mut Context<Self>) {
        if let Err(e) = self.flush_active_save_sync() {
            self.set_toast_auto_clear(format!("{}: {e}", self.catalog.tr("Save failed")), cx);
            return;
        }
        match read_note_content(&meta.path) {
            Ok(content) => {
                let path = meta.path.clone();
                let in_trash = meta.in_trash;
                self.note_gen = self.note_gen.wrapping_add(1);
                self.save_seq = self.save_seq.wrapping_add(1);
                self.editor.load(&content);
                self.active_note = Some(meta);
                self.clear_transient_state();
                self.editor_scroll.offset = 0;
                self.preview_scroll.offset = 0;
                self.search_focused = false;
                if !in_trash {
                    self.record_recent(path);
                }
            }
            Err(e) => {
                self.set_toast_auto_clear(
                    format!("{}: {e}", self.catalog.tr("Failed to open note")),
                    cx,
                );
            }
        }
    }

    fn open_external_or_vault_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Err(e) = self.flush_active_save_sync() {
            self.set_toast_auto_clear(format!("{}: {e}", self.catalog.tr("Save failed")), cx);
            return;
        }
        if let Some(existing) = self.notes.iter().find(|n| n.path == path).cloned() {
            self.open_note_meta(existing, cx);
            return;
        }
        match load_external_note(&path) {
            Ok((meta, content)) => {
                self.note_gen = self.note_gen.wrapping_add(1);
                self.save_seq = self.save_seq.wrapping_add(1);
                self.editor.load(&content);
                self.active_note = Some(meta);
                self.clear_transient_state();
                self.editor_scroll.offset = 0;
                self.preview_scroll.offset = 0;
                self.search_focused = false;
                self.record_recent(path);
            }
            Err(e) => {
                self.set_toast_auto_clear(
                    format!("{}: {e}", self.catalog.tr("Failed to open note")),
                    cx,
                );
            }
        }
    }

    fn create_new_note(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.flush_active_save_sync() {
            self.set_toast_auto_clear(format!("{}: {e}", self.catalog.tr("Save failed")), cx);
            return;
        }
        let target_folder = match &self.filter {
            FolderFilter::Folder(f) => Some(f.clone()),
            _ => None,
        };
        if matches!(self.filter, FolderFilter::Trash | FolderFilter::Pinned) {
            self.filter = FolderFilter::AllNotes;
        }
        let new_note_title = self.catalog.tr("New Note").to_string();
        let template = format!("# {new_note_title}\n\n");
        let heading_col = 2 + new_note_title.chars().count();
        let word_count = template.split_whitespace().count();
        match create_note(&self.vault_dir, target_folder.as_deref(), &template) {
            Ok(path) => {
                let now_epoch = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let new_meta = NoteMeta {
                    path: path.clone(),
                    folder: target_folder.unwrap_or_default(),
                    title: new_note_title,
                    snippet: String::new(),
                    tags: Vec::new(),
                    pinned: false,
                    in_trash: false,
                    external: false,
                    modified_epoch: now_epoch,
                    word_count,
                };
                self.notes.insert(0, new_meta.clone());
                self.open_note_meta(new_meta, cx);
                self.editor.set_cursor(0, heading_col);
                self.caret_blink.reset();
                if self.view_mode == ViewMode::Preview {
                    self.view_mode = ViewMode::Split;
                }
                self.reload_vault_async(cx);
            }
            Err(e) => {
                self.set_toast_auto_clear(format!("{}: {e}", self.catalog.tr("Save failed")), cx);
            }
        }
    }

    fn confirm_new_folder_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dlg) = self.new_folder_dialog.as_mut() else {
            return;
        };
        let Some(clean) = sanitize_folder_name(&dlg.name) else {
            dlg.error = Some(self.catalog.tr("Invalid folder name").to_string());
            return;
        };
        match create_folder(&self.vault_dir, &clean) {
            Ok(folder_name) => {
                self.new_folder_dialog = None;
                if !self.folders.iter().any(|f| f.eq_ignore_ascii_case(&folder_name)) {
                    self.folders.push(folder_name.clone());
                    self.folders.sort();
                }
                self.filter = FolderFilter::Folder(folder_name);
                self.reload_vault_async(cx);
            }
            Err(e) => {
                dlg.error = Some(sanitize_display_text(&e));
            }
        }
    }

    fn toggle_active_pin(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note.clone() else {
            return;
        };
        if note.in_trash || note.external {
            return;
        }
        let next = !note.pinned;
        let vault = self.vault_dir.clone();
        let path = note.path.clone();
        // Optimistic UI update + background persistence
        if let Some(a) = self.active_note.as_mut() {
            a.pinned = next;
        }
        if let Some(entry) = self.notes.iter_mut().find(|n| n.path == path) {
            entry.pinned = next;
        }
        self.notes.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.modified_epoch.cmp(&a.modified_epoch))
                .then_with(|| a.title.cmp(&b.title))
        });
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        if self
            .io_tx
            .send(VaultJob::SetPinned {
                vault,
                path,
                pinned: next,
                reply: reply_tx,
            })
            .is_err()
        {
            return;
        }
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    reply_rx
                        .recv()
                        .unwrap_or_else(|_| Err("pin worker stopped".to_string()))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Err(e) = res {
                    view.set_toast_auto_clear(e, cx);
                    view.reload_vault_async(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn move_active_to_trash(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.flush_active_save_sync() {
            self.set_toast_auto_clear(format!("{}: {e}", self.catalog.tr("Save failed")), cx);
            return;
        }
        let Some(note) = self.active_note.clone() else {
            return;
        };
        if note.in_trash || note.external {
            return;
        }
        match move_note_to_trash(&self.vault_dir, &note.path, &note.folder) {
            Ok(_) => {
                self.recent_notes.remove(&note.path);
                let _ = self
                    .io_tx
                    .send(VaultJob::SaveRecent(self.recent_notes.clone()));
                self.note_gen = self.note_gen.wrapping_add(1);
                self.save_seq = self.save_seq.wrapping_add(1);
                self.active_note = None;
                self.editor.load("");
                self.clear_transient_state();
                self.reload_vault_sync();
                if let Some(next) = self.filtered_notes().into_iter().next() {
                    self.open_note_meta(next, cx);
                }
                self.set_toast_auto_clear(self.catalog.tr("Moved to Trash").to_string(), cx);
            }
            Err(e) => self.set_toast_auto_clear(e, cx),
        }
    }

    fn restore_active_from_trash(&mut self, cx: &mut Context<Self>) {
        self.drain_io_queue();
        let Some(note) = self.active_note.clone() else {
            return;
        };
        if !note.in_trash {
            return;
        }
        match restore_note_from_trash(&self.vault_dir, &note.path) {
            Ok(restored_path) => {
                self.reload_vault_sync();
                self.filter = FolderFilter::AllNotes;
                self.select_note_by_path(&restored_path, cx);
                self.set_toast_auto_clear(self.catalog.tr("Restored note").to_string(), cx);
            }
            Err(e) => self.set_toast_auto_clear(e, cx),
        }
    }

    fn request_empty_trash(&mut self) {
        if !self.notes.iter().any(|n| n.in_trash) {
            return;
        }
        self.menu_bar.close();
        self.open_submenu = None;
        self.context_menu = None;
        self.search_focused = false;
        self.search_selected_all = false;
        self.confirm_empty_trash = true;
    }

    fn cancel_empty_trash(&mut self) {
        self.confirm_empty_trash = false;
    }

    fn confirm_empty_trash_action(&mut self, cx: &mut Context<Self>) {
        self.confirm_empty_trash = false;
        self.empty_vault_trash(cx);
    }

    fn empty_vault_trash(&mut self, cx: &mut Context<Self>) {
        self.drain_io_queue();
        if empty_trash(&self.vault_dir).is_ok() {
            if self.active_note.as_ref().is_some_and(|n| n.in_trash) {
                self.note_gen = self.note_gen.wrapping_add(1);
                self.active_note = None;
                self.editor.load("");
                self.clear_transient_state();
            }
            self.reload_vault_sync();
            self.set_toast_auto_clear(self.catalog.tr("Trash emptied").to_string(), cx);
        }
    }

    fn open_markdown_link(&mut self, url: &str, cx: &mut Context<Self>) -> bool {
        let trimmed = url.trim();
        if !is_safe_link_url(trimmed) {
            self.set_toast_auto_clear(self.catalog.tr("Blocked unsafe link").to_string(), cx);
            return false;
        }
        self.last_opened_link = Some(trimmed.to_string());
        let display_url = sanitize_display_text(trimmed);
        if !cfg!(test) && !self.headless && spawn_open_url(trimmed) {
            self.set_toast_auto_clear(
                format!("{}: {display_url}", self.catalog.tr("Opened link")),
                cx,
            );
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(trimmed.to_string()));
            self.set_toast_auto_clear(
                format!(
                    "{}: {display_url}",
                    self.catalog.tr("Copied link to clipboard")
                ),
                cx,
            );
        }
        true
    }

    fn open_file_panel(&mut self, cx: &mut Context<Self>) {
        if self.active_filepanel {
            return;
        }
        self.active_filepanel = true;
        let title = self.catalog.tr("Open Markdown File").to_string();
        let default_dir = self.vault_dir.clone();
        cx.spawn(async move |this, cx| {
            let chosen = cx
                .background_executor()
                .spawn(async move { run_open_filepanel(&title, &default_dir) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.active_filepanel = false;
                if let Some(path) = chosen {
                    view.open_external_or_vault_file(path, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_export(&mut self, as_html: bool, cx: &mut Context<Self>) {
        if self.exporting || self.active_filepanel {
            return;
        }
        let Some(note) = self.active_note.clone() else {
            return;
        };
        self.exporting = true;
        self.active_filepanel = true;
        let title_str = note.title.clone();
        let content = self.editor.text();
        let ext = if as_html { "html" } else { "md" };
        let default_name = format!("{}.{ext}", slugify_filename(&note.title));
        let panel_title = self
            .catalog
            .tr(if as_html {
                "Export as HTML…"
            } else {
                "Export as Markdown…"
            })
            .to_string();
        let ok_msg = self
            .catalog
            .tr(if as_html {
                "Exported HTML"
            } else {
                "Exported Markdown"
            })
            .to_string();
        let fail_msg = self.catalog.tr("Export failed").to_string();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let Some(target) = run_save_filepanel(&panel_title, &default_name) else {
                        return Ok(None);
                    };
                    if as_html {
                        export_note_html(&target, &title_str, &content)?;
                    } else {
                        export_note_markdown(&target, &content)?;
                    }
                    Ok::<Option<PathBuf>, String>(Some(target))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.exporting = false;
                view.active_filepanel = false;
                match res {
                    Ok(Some(p)) => view.set_toast(format!("{ok_msg}: {}", p.display())),
                    Ok(None) => {}
                    Err(e) => view.set_toast(format!("{fail_msg}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_page_setup(&mut self, cx: &mut Context<Self>) {
        if self.printing {
            return;
        }
        self.printing = true;
        let current = self.print_settings.clone();
        let title = self
            .active_note
            .as_ref()
            .map(|n| n.title.clone())
            .unwrap_or_else(|| "Notes".to_string());
        let ok_msg = self.catalog.tr("Page Setup updated").to_string();
        let fail_prefix = self.catalog.tr("Print failed").to_string();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { print_page_setup(&title, current.as_deref()) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.printing = false;
                match res {
                    Ok(Some(bytes)) => {
                        view.print_settings = Some(bytes);
                        view.set_toast(ok_msg);
                    }
                    Ok(None) => {}
                    Err(e) => view.set_toast(format!("{fail_prefix}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn handle_print(&mut self, cx: &mut Context<Self>) {
        if self.printing {
            return;
        }
        let Some(note) = self.active_note.clone() else {
            return;
        };
        self.printing = true;
        self.cancel_print.store(false, Ordering::SeqCst);
        let cancel = Arc::clone(&self.cancel_print);
        let current = self.print_settings.clone();
        let title = note.title.clone();
        let content = self.editor.text();
        let printed_word = self.catalog.tr("Printed").to_string();
        let pages_word = self.catalog.tr("pages").to_string();
        let fail_prefix = self.catalog.tr("Print failed").to_string();
        let start_exceeds_tpl = self
            .catalog
            .tr("Selected start page {start} exceeds document length ({total})")
            .to_string();
        let invalid_range_tpl = self
            .catalog
            .tr("Invalid page range {first}–{last}")
            .to_string();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let configured =
                        PrintJob::configure(&title, current.as_deref(), MAX_PRINT_PAGES)?;
                    let Some((mut job, info, updated_settings)) = configured else {
                        return Ok(None);
                    };
                    if cancel.load(Ordering::SeqCst) {
                        return Ok(None);
                    }
                    let doc = PrintDocument::build(
                        &title,
                        &content,
                        info.printable_width_pt,
                        info.printable_height_pt,
                    );
                    let exact_total = doc.total_pages();
                    if info.first_page > exact_total {
                        let start_s = info.first_page.to_string();
                        let total_s = exact_total.to_string();
                        return Err(format_localized_single_pass(
                            &start_exceeds_tpl,
                            &[("{start}", &start_s), ("{total}", &total_s)],
                        ));
                    }
                    let first = info.first_page.max(1);
                    let last = info.last_page.min(exact_total);
                    if last < first {
                        let first_s = first.to_string();
                        let last_s = last.to_string();
                        return Err(format_localized_single_pass(
                            &invalid_range_tpl,
                            &[("{first}", &first_s), ("{last}", &last_s)],
                        ));
                    }
                    job.begin()?;
                    let mut spooled = 0usize;
                    for page_num in first..=last {
                        if cancel.load(Ordering::SeqCst) {
                            return Ok(None);
                        }
                        let rendered = doc.render_page(page_num);
                        job.spool_rgba_page(&rendered.rgba, rendered.width, rendered.height)?;
                        spooled += 1;
                    }
                    if cancel.load(Ordering::SeqCst) {
                        return Ok(None);
                    }
                    job.commit()?;
                    Ok::<Option<(usize, Vec<u8>)>, String>(Some((spooled, updated_settings)))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.printing = false;
                match res {
                    Ok(Some((spooled, updated))) => {
                        view.print_settings = Some(updated);
                        view.set_toast(format!("{printed_word} {spooled} {pages_word}"));
                    }
                    Ok(None) => {}
                    Err(e) => view.set_toast(format!("{fail_prefix}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ensure_cursor_visible(&mut self) {
        self.pending_scroll_to_cursor = true;
    }

    fn cursor_visual_row_index(&self) -> Option<usize> {
        let mut fallback = None;
        for (i, vr) in self.editor_visual_rows.iter().enumerate() {
            if vr.line_idx == self.editor.cursor_line {
                fallback = Some(i);
                if self.editor.cursor_col >= vr.start_char && self.editor.cursor_col <= vr.end_char
                {
                    let is_last_of_line = self
                        .editor_visual_rows
                        .get(i + 1)
                        .is_none_or(|nxt| nxt.line_idx != vr.line_idx);
                    if self.editor.cursor_col < vr.end_char || is_last_of_line {
                        return Some(i);
                    }
                }
            }
        }
        fallback
    }

    fn duplicate_active_note(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.flush_active_save_sync() {
            self.set_toast_auto_clear(format!("{}: {e}", self.catalog.tr("Save failed")), cx);
            return;
        }
        let Some(note) = self.active_note.clone() else {
            return;
        };
        if note.in_trash || note.external {
            return;
        }
        let folder_opt = (!note.folder.is_empty()).then_some(note.folder.as_str());
        let content = self.editor.text();
        match create_note(&self.vault_dir, folder_opt, &content) {
            Ok(path) => {
                self.reload_vault_sync();
                self.select_note_by_path(&path, cx);
                self.set_toast_auto_clear(self.catalog.tr("Duplicated note").to_string(), cx);
            }
            Err(e) => {
                self.set_toast_auto_clear(format!("{}: {e}", self.catalog.tr("Save failed")), cx);
            }
        }
    }

    fn open_context_menu(&mut self, pos_x: f32, pos_y: f32, target: ContextMenuTarget) {
        if !pos_x.is_finite() || !pos_y.is_finite() {
            return;
        }
        self.menu_bar.close();
        self.open_submenu = None;
        self.editor_selecting = false;
        self.context_menu = Some(ContextMenuState {
            x: pos_x,
            y: pos_y,
            target,
        });
    }

    fn dispatch_cmd(&mut self, cmd: NotesCmd, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_bar.close();
        self.open_submenu = None;
        self.context_menu = None;
        match cmd {
            NotesCmd::NewNote => self.create_new_note(cx),
            NotesCmd::NewFolder => {
                self.search_focused = false;
                self.search_selected_all = false;
                self.new_folder_dialog = Some(NewFolderDialog {
                    name: String::new(),
                    error: None,
                    selected_all: false,
                });
                self.caret_blink.reset();
            }
            NotesCmd::OpenFile => self.open_file_panel(cx),
            NotesCmd::OpenRecent(idx) => {
                if let Some(path) = self.recent_notes.entries().get(idx).cloned() {
                    if is_regular_file_nofollow(&path) {
                        self.open_external_or_vault_file(path, cx);
                    } else {
                        self.recent_notes.remove(&path);
                        let _ = self
                            .io_tx
                            .send(VaultJob::SaveRecent(self.recent_notes.clone()));
                        self.set_toast_auto_clear(
                            self.catalog.tr("Failed to open note").to_string(),
                            cx,
                        );
                    }
                }
            }
            NotesCmd::ClearRecent => {
                self.recent_notes.clear();
                let _ = self
                    .io_tx
                    .send(VaultJob::SaveRecent(self.recent_notes.clone()));
            }
            NotesCmd::SaveNow => self.save_active_async(true, cx),
            NotesCmd::ExportHtml => self.handle_export(true, cx),
            NotesCmd::ExportMarkdown => self.handle_export(false, cx),
            NotesCmd::PageSetup => self.handle_page_setup(cx),
            NotesCmd::Print => self.handle_print(cx),
            NotesCmd::MoveToTrash => self.move_active_to_trash(cx),
            NotesCmd::RestoreFromTrash => self.restore_active_from_trash(cx),
            NotesCmd::EmptyTrash => self.request_empty_trash(),
            NotesCmd::Quit => {
                self.cancel_print.store(true, Ordering::SeqCst);
                let _ = self.flush_active_save_sync();
                window.remove_window();
                cx.quit();
            }
            NotesCmd::Undo => {
                if self.active_is_editable() && self.editor.undo() {
                    self.selected_preview_block = None;
                    self.ensure_cursor_visible();
                    self.schedule_autosave(cx);
                }
            }
            NotesCmd::Redo => {
                if self.active_is_editable() && self.editor.redo() {
                    self.selected_preview_block = None;
                    self.ensure_cursor_visible();
                    self.schedule_autosave(cx);
                }
            }
            NotesCmd::Cut => {
                if self.active_is_editable()
                    && let Some(cut_txt) = self.editor.cut_selection()
                {
                    let safe_cut = sanitize_multiline_text(&cut_txt);
                    cx.write_to_clipboard(ClipboardItem::new_string(safe_cut));
                    self.selected_preview_block = None;
                    self.ensure_cursor_visible();
                    self.schedule_autosave(cx);
                    self.set_toast_auto_clear(
                        self.catalog.tr("Copied to clipboard").to_string(),
                        cx,
                    );
                }
            }
            NotesCmd::Copy => {
                if self.active_note.is_some() {
                    let payload = if self.view_mode != ViewMode::Preview
                        && let Some(sel) = self.editor.selected_text()
                    {
                        sel
                    } else if let Some(idx) = self.selected_preview_block {
                        self.ensure_preview_blocks_cached();
                        self.cached_preview_blocks
                            .get(idx)
                            .map(block_plain_text)
                            .unwrap_or_else(|| self.editor.text())
                    } else {
                        self.editor.text()
                    };
                    let safe_payload = sanitize_multiline_text(&payload);
                    cx.write_to_clipboard(ClipboardItem::new_string(safe_payload));
                    self.set_toast_auto_clear(
                        self.catalog.tr("Copied to clipboard").to_string(),
                        cx,
                    );
                }
            }
            NotesCmd::CopyNote => {
                if self.active_note.is_some() {
                    let safe_note = sanitize_multiline_text(&self.editor.text());
                    cx.write_to_clipboard(ClipboardItem::new_string(safe_note));
                    self.set_toast_auto_clear(
                        self.catalog.tr("Copied to clipboard").to_string(),
                        cx,
                    );
                }
            }
            NotesCmd::CopyAsHtml => {
                if let Some(note) = &self.active_note {
                    let html = render_markdown_to_html(&note.title, &self.editor.text());
                    if html.len() <= MAX_CLIPBOARD_HTML_BYTES {
                        cx.write_to_clipboard(ClipboardItem::new_string(html));
                        self.set_toast_auto_clear(
                            self.catalog.tr("Copied HTML to clipboard").to_string(),
                            cx,
                        );
                    } else {
                        self.set_toast_auto_clear(
                            format!("{}: >4 MiB", self.catalog.tr("Export failed")),
                            cx,
                        );
                    }
                }
            }
            NotesCmd::Paste => {
                if self.active_is_editable()
                    && let Some(item) = cx.read_from_clipboard()
                    && let Some(txt) = item.text()
                    && txt.len() <= MAX_CLIPBOARD_PASTE_BYTES
                {
                    let clean = sanitize_multiline_text(&txt);
                    if self.editor.insert_str(&clean) {
                        self.selected_preview_block = None;
                        self.ensure_cursor_visible();
                        self.schedule_autosave(cx);
                    }
                }
            }
            NotesCmd::SelectAll => {
                if self.active_is_editable() {
                    if self.view_mode == ViewMode::Preview {
                        self.clear_transient_state();
                        self.view_mode = ViewMode::Edit;
                    }
                    self.selected_preview_block = None;
                    self.editor.select_all();
                }
            }
            NotesCmd::DuplicateNote => self.duplicate_active_note(cx),
            NotesCmd::FocusSearch => {
                self.search_focused = true;
                self.caret_blink.reset();
            }
            NotesCmd::TogglePin => self.toggle_active_pin(cx),
            NotesCmd::FormatBold => {
                if self.active_is_editable() {
                    self.selected_preview_block = None;
                    self.editor.insert_inline_format("**", "bold", "**");
                    self.ensure_cursor_visible();
                    self.schedule_autosave(cx);
                }
            }
            NotesCmd::FormatItalic => {
                if self.active_is_editable() {
                    self.selected_preview_block = None;
                    self.editor.insert_inline_format("*", "italic", "*");
                    self.ensure_cursor_visible();
                    self.schedule_autosave(cx);
                }
            }
            NotesCmd::FormatCode => {
                if self.active_is_editable() {
                    self.selected_preview_block = None;
                    self.editor.insert_inline_format("`", "code", "`");
                    self.ensure_cursor_visible();
                    self.schedule_autosave(cx);
                }
            }
            NotesCmd::FormatHeading => {
                if self.active_is_editable() {
                    self.selected_preview_block = None;
                    self.editor.toggle_line_prefix("## ");
                    self.ensure_cursor_visible();
                    self.schedule_autosave(cx);
                }
            }
            NotesCmd::FormatChecklist => {
                if self.active_is_editable() {
                    self.selected_preview_block = None;
                    self.editor.toggle_line_prefix("- [ ] ");
                    self.ensure_cursor_visible();
                    self.schedule_autosave(cx);
                }
            }
            NotesCmd::FormatBullet => {
                if self.active_is_editable() {
                    self.selected_preview_block = None;
                    self.editor.toggle_line_prefix("- ");
                    self.ensure_cursor_visible();
                    self.schedule_autosave(cx);
                }
            }
            NotesCmd::FormatCodeBlock => {
                if self.active_is_editable() {
                    self.selected_preview_block = None;
                    self.editor.insert_code_block();
                    self.ensure_cursor_visible();
                    self.schedule_autosave(cx);
                }
            }
            NotesCmd::SetViewMode(mode) => {
                if self.view_mode != mode {
                    self.clear_transient_state();
                    self.view_mode = mode;
                }
            }
            NotesCmd::ToggleSidebar => {
                self.show_sidebar = !self.show_sidebar;
            }
        }
        cx.notify();
    }

    fn run_e2e_action(&mut self, action: E2eAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            E2eAction::SleepMs(_) => {}
            E2eAction::Quit => self.dispatch_cmd(NotesCmd::Quit, window, cx),
            E2eAction::TypeText(text) => {
                if let Some(d) = self.new_folder_dialog.as_mut() {
                    if d.selected_all {
                        d.name.clear();
                        d.selected_all = false;
                    }
                    for ch in sanitize_display_text(&text).chars() {
                        if d.name.chars().count() < 48 {
                            d.name.push(ch);
                        }
                    }
                    d.error = None;
                } else if self.search_focused {
                    if self.search_selected_all {
                        self.search_query.clear();
                        self.search_selected_all = false;
                    }
                    for ch in sanitize_display_text(&text).chars() {
                        if self.search_query.chars().count() < 80 {
                            self.search_query.push(ch);
                        }
                    }
                    self.list_scroll.offset = 0;
                } else if self.view_mode != ViewMode::Preview && self.active_is_editable() {
                    self.menu_bar.close();
                    self.open_submenu = None;
                    self.context_menu = None;
                    let clean = sanitize_multiline_text(&text);
                    if self.editor.insert_str(&clean) {
                        self.selected_preview_block = None;
                        self.ensure_cursor_visible();
                        self.schedule_autosave(cx);
                    }
                }
                self.caret_blink.reset();
                cx.notify();
            }
            E2eAction::Key(k) => {
                let ev = KeyDownEvent {
                    keystroke: gpui::Keystroke {
                        modifiers: gpui::Modifiers::default(),
                        key: k,
                        key_char: None,
                    },
                    is_held: false,
                    prefer_character_input: false,
                };
                self.on_key_down(&ev, window, cx);
            }
            E2eAction::Marker(path) => {
                let _ = self.flush_active_save_sync();
                let trash_count = self.notes.iter().filter(|n| n.in_trash).count();
                let active_title = self
                    .active_note
                    .as_ref()
                    .map(|n| n.title.as_str())
                    .unwrap_or("");
                let active_pinned = self.active_note.as_ref().is_some_and(|n| n.pinned);
                let active_in_trash = self.active_note.as_ref().is_some_and(|n| n.in_trash);
                let modal = if self.confirm_empty_trash {
                    "confirm_empty_trash"
                } else if self.new_folder_dialog.is_some() {
                    "new_folder"
                } else {
                    "none"
                };
                let content = format!(
                    "filter={:?}\nview={:?}\nnotes={}\ntrash={}\nfolders={}\nactive_title={}\nactive_pinned={}\nactive_in_trash={}\nmodal={}\n",
                    self.filter,
                    self.view_mode,
                    self.notes.len(),
                    trash_count,
                    self.folders.join(","),
                    active_title,
                    active_pinned,
                    active_in_trash,
                    modal,
                );
                write_e2e_marker(&path, &content);
            }
            E2eAction::Cmd(raw) => {
                let trimmed = raw.trim();
                let lower = trimmed.to_ascii_lowercase();
                match lower.as_str() {
                    "new" | "new-note" => self.dispatch_cmd(NotesCmd::NewNote, window, cx),
                    "new-folder" => self.dispatch_cmd(NotesCmd::NewFolder, window, cx),
                    "save" => {
                        let _ = self.flush_active_save_sync();
                        cx.notify();
                    }
                    "pin" | "toggle-pin" => self.dispatch_cmd(NotesCmd::TogglePin, window, cx),
                    "duplicate" => self.dispatch_cmd(NotesCmd::DuplicateNote, window, cx),
                    "trash" | "move-to-trash" => {
                        self.dispatch_cmd(NotesCmd::MoveToTrash, window, cx)
                    }
                    "restore" | "restore-from-trash" => {
                        self.dispatch_cmd(NotesCmd::RestoreFromTrash, window, cx)
                    }
                    "empty-trash" => self.dispatch_cmd(NotesCmd::EmptyTrash, window, cx),
                    "confirm-empty-trash" => {
                        if self.confirm_empty_trash {
                            self.confirm_empty_trash_action(cx);
                            cx.notify();
                        }
                    }
                    "cancel-empty-trash" => {
                        self.cancel_empty_trash();
                        cx.notify();
                    }
                    "format-bold" => self.dispatch_cmd(NotesCmd::FormatBold, window, cx),
                    "format-italic" => self.dispatch_cmd(NotesCmd::FormatItalic, window, cx),
                    "format-code" => self.dispatch_cmd(NotesCmd::FormatCode, window, cx),
                    "format-heading" => self.dispatch_cmd(NotesCmd::FormatHeading, window, cx),
                    "format-checklist" => self.dispatch_cmd(NotesCmd::FormatChecklist, window, cx),
                    "format-bullet" => self.dispatch_cmd(NotesCmd::FormatBullet, window, cx),
                    "format-code-block" => self.dispatch_cmd(NotesCmd::FormatCodeBlock, window, cx),
                    "view-edit" => {
                        self.dispatch_cmd(NotesCmd::SetViewMode(ViewMode::Edit), window, cx)
                    }
                    "view-split" => {
                        self.dispatch_cmd(NotesCmd::SetViewMode(ViewMode::Split), window, cx)
                    }
                    "view-preview" => {
                        self.dispatch_cmd(NotesCmd::SetViewMode(ViewMode::Preview), window, cx)
                    }
                    "toggle-sidebar" => self.dispatch_cmd(NotesCmd::ToggleSidebar, window, cx),
                    "filter-all" => {
                        self.filter = FolderFilter::AllNotes;
                        self.list_scroll.offset = 0;
                        cx.notify();
                    }
                    "filter-pinned" => {
                        self.filter = FolderFilter::Pinned;
                        self.list_scroll.offset = 0;
                        cx.notify();
                    }
                    "filter-trash" => {
                        self.filter = FolderFilter::Trash;
                        self.list_scroll.offset = 0;
                        if let Some(first) = self.filtered_notes().into_iter().next() {
                            self.open_note_meta(first, cx);
                        }
                        cx.notify();
                    }
                    "focus-search" => self.dispatch_cmd(NotesCmd::FocusSearch, window, cx),
                    "clear-search" => {
                        self.search_query.clear();
                        self.search_selected_all = false;
                        self.list_scroll.offset = 0;
                        cx.notify();
                    }
                    "undo" => self.dispatch_cmd(NotesCmd::Undo, window, cx),
                    "redo" => self.dispatch_cmd(NotesCmd::Redo, window, cx),
                    "select-all" => self.dispatch_cmd(NotesCmd::SelectAll, window, cx),
                    "copy" => self.dispatch_cmd(NotesCmd::Copy, window, cx),
                    "copy-note" => self.dispatch_cmd(NotesCmd::CopyNote, window, cx),
                    "copy-html" => self.dispatch_cmd(NotesCmd::CopyAsHtml, window, cx),
                    "quit" => self.dispatch_cmd(NotesCmd::Quit, window, cx),
                    _ => {
                        if let Some(rest) = lower.strip_prefix("toggle-checklist ") {
                            if let Ok(line_idx) = rest.trim().parse::<usize>()
                                && self.active_is_editable()
                            {
                                let current = self.editor.text();
                                if let Some(updated) = toggle_checklist_line(&current, line_idx) {
                                    self.editor.replace_content_preserving_undo(&updated);
                                    let _ = self.flush_active_save_sync();
                                    cx.notify();
                                }
                            }
                        } else if let Some(rest) = trimmed.strip_prefix("filter-folder ") {
                            self.filter = FolderFilter::Folder(rest.trim().to_string());
                            self.list_scroll.offset = 0;
                            cx.notify();
                        } else if let Some(rest) = trimmed.strip_prefix("filter-tag ") {
                            self.filter = FolderFilter::Tag(
                                rest.trim().trim_start_matches('#').to_ascii_lowercase(),
                            );
                            self.list_scroll.offset = 0;
                            cx.notify();
                        } else if let Some(rest) = trimmed.strip_prefix("search ") {
                            self.search_focused = true;
                            self.search_query = sanitize_display_text(rest.trim());
                            self.search_selected_all = false;
                            self.list_scroll.offset = 0;
                            cx.notify();
                        }
                    }
                }
            }
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key_lower = event.keystroke.key.to_ascii_lowercase();
        let key = key_lower.as_str();
        let mods = event.keystroke.modifiers;
        let cmd_mod = is_cmd_modifier(mods);

        // 0. Empty Trash confirmation modal capture (Cancel is the safe default;
        // Enter/Escape both dismiss safely so accidental Enter never wipes Trash)
        if self.confirm_empty_trash {
            match key {
                "escape" | "enter" | "return" => self.cancel_empty_trash(),
                _ => {}
            }
            cx.notify();
            return;
        }

        // 1. Modal dialog input capture
        if self.new_folder_dialog.is_some() {
            self.caret_blink.reset();
            if cmd_mod {
                match key {
                    "v" => {
                        if let Some(item) = cx.read_from_clipboard()
                            && let Some(txt) = item.text()
                            && txt.len() <= MAX_CLIPBOARD_PASTE_BYTES
                            && let Some(d) = self.new_folder_dialog.as_mut()
                        {
                            if d.selected_all {
                                d.name.clear();
                                d.selected_all = false;
                            }
                            let remaining = 48usize.saturating_sub(d.name.chars().count());
                            for ch in sanitize_display_text(&txt).chars().take(remaining) {
                                d.name.push(ch);
                            }
                            d.error = None;
                        }
                    }
                    "c" => {
                        if let Some(d) = self.new_folder_dialog.as_ref()
                            && !d.name.is_empty()
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(d.name.clone()));
                        }
                    }
                    "x" => {
                        if let Some(d) = self.new_folder_dialog.as_mut()
                            && !d.name.is_empty()
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(d.name.clone()));
                            d.name.clear();
                            d.error = None;
                            d.selected_all = false;
                        }
                    }
                    "a" => {
                        if let Some(d) = self.new_folder_dialog.as_mut() {
                            d.selected_all = !d.name.is_empty();
                        }
                    }
                    "backspace" => {
                        if let Some(d) = self.new_folder_dialog.as_mut() {
                            d.name.clear();
                            d.error = None;
                            d.selected_all = false;
                        }
                    }
                    _ => {}
                }
                cx.notify();
                return;
            }
            match key {
                "escape" => {
                    self.new_folder_dialog = None;
                }
                "enter" | "return" => {
                    self.confirm_new_folder_dialog(cx);
                }
                "backspace" => {
                    if let Some(d) = self.new_folder_dialog.as_mut() {
                        if d.selected_all {
                            d.name.clear();
                            d.selected_all = false;
                        } else {
                            d.name.pop();
                        }
                        d.error = None;
                    }
                }
                _ => {
                    if let Some(ref kc) = event.keystroke.key_char
                        && let Some(d) = self.new_folder_dialog.as_mut()
                    {
                        let clean: Vec<char> = kc
                            .chars()
                            .filter(|&ch| !is_unsafe_display_char(ch))
                            .collect();
                        if !clean.is_empty() {
                            if d.selected_all {
                                d.name.clear();
                                d.selected_all = false;
                            }
                            for ch in clean {
                                if d.name.chars().count() < 48 {
                                    d.name.push(ch);
                                    d.error = None;
                                }
                            }
                        }
                    }
                }
            }
            cx.notify();
            return;
        }

        // 2. Escape closes context menu, menu bar, selection, or search
        if key == "escape" {
            if self.context_menu.take().is_some() {
                cx.notify();
                return;
            }
            if self.menu_bar.open_menu.is_some() {
                self.menu_bar.close();
                self.open_submenu = None;
            } else if self.search_focused {
                if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.search_selected_all = false;
                } else {
                    self.search_focused = false;
                    self.search_selected_all = false;
                }
            } else if self.editor.has_selection() {
                self.editor.clear_selection();
            } else if self.selected_preview_block.is_some() {
                self.selected_preview_block = None;
            }
            cx.notify();
            return;
        }

        // 3. Search input intercepts search-scoped shortcuts BEFORE global note-mutating shortcuts
        if self.search_focused {
            self.caret_blink.reset();
            self.menu_bar.close();
            self.open_submenu = None;
            if cmd_mod {
                match key {
                    "q" => {
                        self.dispatch_cmd(NotesCmd::Quit, window, cx);
                        return;
                    }
                    "f" => return,
                    "a" => {
                        self.search_selected_all = !self.search_query.is_empty();
                        cx.notify();
                        return;
                    }
                    "x" => {
                        if !self.search_query.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                self.search_query.clone(),
                            ));
                            self.search_query.clear();
                            self.search_selected_all = false;
                            self.list_scroll.offset = 0;
                            cx.notify();
                        }
                        return;
                    }
                    "v" => {
                        if let Some(item) = cx.read_from_clipboard()
                            && let Some(txt) = item.text()
                            && txt.len() <= MAX_CLIPBOARD_PASTE_BYTES
                        {
                            if self.search_selected_all {
                                self.search_query.clear();
                                self.search_selected_all = false;
                            }
                            let remaining = 80usize.saturating_sub(self.search_query.chars().count());
                            for ch in sanitize_display_text(&txt).chars().take(remaining) {
                                self.search_query.push(ch);
                            }
                            self.list_scroll.offset = 0;
                            cx.notify();
                        }
                        return;
                    }
                    "c" => {
                        if !self.search_query.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                self.search_query.clone(),
                            ));
                        }
                        return;
                    }
                    "backspace" => {
                        self.search_query.clear();
                        self.search_selected_all = false;
                        self.list_scroll.offset = 0;
                        cx.notify();
                        return;
                    }
                    _ => return,
                }
            }
            match key {
                "backspace" => {
                    if self.search_selected_all {
                        self.search_query.clear();
                        self.search_selected_all = false;
                    } else {
                        self.search_query.pop();
                    }
                    self.list_scroll.offset = 0;
                }
                "enter" | "return" => {
                    self.search_focused = false;
                    self.search_selected_all = false;
                    if let Some(first) = self.filtered_notes().into_iter().next() {
                        self.open_note_meta(first, cx);
                    }
                }
                _ => {
                    if let Some(ref kc) = event.keystroke.key_char {
                        let clean: Vec<char> = kc
                            .chars()
                            .filter(|&ch| !is_unsafe_display_char(ch))
                            .collect();
                        if !clean.is_empty() {
                            if self.search_selected_all {
                                self.search_query.clear();
                                self.search_selected_all = false;
                            }
                            for ch in clean {
                                if self.search_query.chars().count() < 80 {
                                    self.search_query.push(ch);
                                    self.list_scroll.offset = 0;
                                }
                            }
                        }
                    }
                }
            }
            cx.notify();
            return;
        }

        // 4. Global Alt/Ctrl shortcuts (only when search box is NOT focused)
        if cmd_mod {
            let cmd = match (key, mods.shift) {
                ("n", true) => Some(NotesCmd::NewFolder),
                ("n", false) => Some(NotesCmd::NewNote),
                ("o", false) => Some(NotesCmd::OpenFile),
                ("s", false) => Some(NotesCmd::SaveNow),
                ("p", false) => Some(NotesCmd::Print),
                ("q", false) => Some(NotesCmd::Quit),
                ("f", false) => Some(NotesCmd::FocusSearch),
                ("z", false) => Some(NotesCmd::Undo),
                ("y", false) => Some(NotesCmd::Redo),
                ("z", true) => Some(NotesCmd::Redo),
                ("x", false) => Some(NotesCmd::Cut),
                ("c", false) => Some(NotesCmd::Copy),
                ("v", false) => Some(NotesCmd::Paste),
                ("a", false) => Some(NotesCmd::SelectAll),
                ("b", false) => Some(NotesCmd::FormatBold),
                ("i", false) => Some(NotesCmd::FormatItalic),
                ("k", false) => Some(NotesCmd::FormatCode),
                ("h", false) => Some(NotesCmd::FormatHeading),
                ("l", false) => Some(NotesCmd::FormatChecklist),
                ("1", false) => Some(NotesCmd::SetViewMode(ViewMode::Edit)),
                ("2", false) => Some(NotesCmd::SetViewMode(ViewMode::Split)),
                ("3", false) => Some(NotesCmd::SetViewMode(ViewMode::Preview)),
                ("backspace", false) => Some(NotesCmd::MoveToTrash),
                _ => None,
            };
            if let Some(c) = cmd {
                self.dispatch_cmd(c, window, cx);
                return;
            }
        }

        // 5. Editor navigation & editing (when in Edit or Split mode and note is editable)
        if self.view_mode == ViewMode::Preview || !self.active_is_editable() {
            return;
        }

        self.menu_bar.close();
        self.open_submenu = None;
        self.context_menu = None;
        self.selected_preview_block = None;

        let mut modified = false;
        let ext = mods.shift;
        match key {
            "left" => self.editor.move_left_ext(ext),
            "right" => self.editor.move_right_ext(ext),
            "up" => self.editor.move_up_ext(ext),
            "down" => self.editor.move_down_ext(ext),
            "home" => self.editor.move_home_ext(ext),
            "end" => self.editor.move_end_ext(ext),
            "pageup" => self.editor.move_page_ext(-12, ext),
            "pagedown" => self.editor.move_page_ext(12, ext),
            "enter" | "return" => {
                self.editor.insert_newline_smart();
                modified = true;
            }
            "backspace" => {
                self.editor.backspace();
                modified = true;
            }
            "delete" => {
                self.editor.delete_forward();
                modified = true;
            }
            "tab" => {
                self.editor.indent_line(mods.shift);
                modified = true;
            }
            _ if !cmd_mod => {
                if let Some(ref kc) = event.keystroke.key_char {
                    let clean: String = kc
                        .chars()
                        .filter(|&c| !is_unsafe_display_char(c))
                        .collect();
                    if !clean.is_empty() && self.editor.insert_str(&clean) {
                        modified = true;
                    }
                }
            }
            _ => {}
        }

        self.caret_blink.reset();
        self.ensure_cursor_visible();
        if modified {
            self.schedule_autosave(cx);
        }
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button != Some(MouseButton::Left) {
            let mut changed = false;
            if self.editor_selecting {
                self.editor_selecting = false;
                changed = true;
            }
            if self.active_drag.take().is_some() {
                self.sidebar_scroll.end_drag();
                self.list_scroll.end_drag();
                self.editor_scroll.end_drag();
                self.preview_scroll.end_drag();
                changed = true;
            }
            if changed {
                cx.notify();
            }
            return;
        }
        if let Some((target, track_h)) = self.active_drag {
            let y = f32::from(event.position.y);
            if !y.is_finite() || track_h <= 1.0 {
                return;
            }
            let sb = match target {
                DragTarget::Sidebar => &mut self.sidebar_scroll,
                DragTarget::List => &mut self.list_scroll,
                DragTarget::Editor => {
                    self.pending_scroll_to_cursor = false;
                    &mut self.editor_scroll
                }
                DragTarget::Preview => &mut self.preview_scroll,
            };
            sb.drag_to(y, track_h);
            cx.notify();
            return;
        }
        if self.editor_selecting
            && self.view_mode != ViewMode::Preview
            && self.context_menu.is_none()
            && self.new_folder_dialog.is_none()
            && !self.editor_visible_shapes.is_empty()
        {
            let y = f32::from(event.position.y);
            let x = f32::from(event.position.x);
            if y.is_finite() && x.is_finite() && self.editor_row_h > 1.0 {
                let rel_y = (y - self.editor_body_origin_y).max(0.0);
                let row_idx = ((rel_y / self.editor_row_h).floor() as usize)
                    .min(self.editor_visible_shapes.len() - 1);
                let (ref vr, ref shaped) = self.editor_visible_shapes[row_idx];
                let local_x = (x - self.editor_text_origin_x).max(0.0);
                let byte_idx = shaped.closest_index_for_x(px(local_x));
                let col = vr.col_for_display_byte(byte_idx);
                self.editor.set_cursor_ext(vr.line_idx, col, true);
                cx.notify();
            }
        }
    }

    fn on_mouse_up(&mut self, _event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        if self.editor_selecting {
            self.editor_selecting = false;
            changed = true;
        }
        if self.active_drag.take().is_some() {
            self.sidebar_scroll.end_drag();
            self.list_scroll.end_drag();
            self.editor_scroll.end_drag();
            self.preview_scroll.end_drag();
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }
}

impl Render for NotesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus_handle.is_focused(window) {
            window.focus(&self.focus_handle, cx);
        }

        if let Some((_, ts)) = &self.status_toast
            && ts.elapsed() > Duration::from_secs(4)
        {
            self.status_toast = None;
        }

        let pal = self.colors();
        let s = self.ui_scale();
        let vp = window.viewport_size();
        let vp_h = f32::from(vp.height).max(420.0);
        let vp_w = f32::from(vp.width).max(640.0);

        let menu_bar_h = renku_menu_bar_height(&self.theme);
        let toolbar_h = (42.0 * s).round();
        let status_bar_h = (26.0 * s).round();
        let body_h = (vp_h - menu_bar_h - toolbar_h - status_bar_h).max(200.0);
        let sidebar_w = if self.show_sidebar {
            (196.0 * s).round()
        } else {
            0.0
        };
        let list_w = (248.0 * s).round().min((vp_w * 0.30).round()).max(180.0);

        let filtered = self.filtered_notes();
        let all_count = self.notes.iter().filter(|n| !n.in_trash).count();
        let pinned_count = self.notes.iter().filter(|n| !n.in_trash && n.pinned).count();
        let trash_count = self.notes.iter().filter(|n| n.in_trash).count();

        let menu_spec = build_notes_menus(
            &self.catalog,
            &self.recent_notes,
            &NotesMenuState {
                has_note: self.active_note.is_some(),
                note_in_trash: self.active_note.as_ref().is_some_and(|n| n.in_trash),
                note_pinned: self.active_note.as_ref().is_some_and(|n| n.pinned),
                note_external: self.active_note.as_ref().is_some_and(|n| n.external),
                trash_non_empty: trash_count > 0,
                can_undo: self.editor.can_undo(),
                can_redo: self.editor.can_redo(),
                has_selection: self.editor.has_selection(),
                view_mode: self.view_mode,
                show_sidebar: self.show_sidebar,
                printing: self.printing,
            },
        );
        self.menu_bar.menus = menu_spec.menus;
        let item_cmds = menu_spec.item_cmds;
        let sub_cmds = menu_spec.sub_cmds;
        let menu_open = self.menu_bar.open_menu.is_some();

        let ent_toggle = cx.entity().clone();
        let ent_hover = cx.entity().clone();
        let ent_sub = cx.entity().clone();
        let ent_sel = cx.entity().clone();
        let ent_subsel = cx.entity().clone();
        let menu_bar_el = renku_menu_bar_with_submenus(
            &self.theme,
            &self.menu_bar,
            self.open_submenu,
            move |idx, _ev, _win, cx| {
                ent_toggle.update(cx, |this, cx| {
                    this.menu_bar.toggle(idx);
                    this.open_submenu = None;
                    cx.notify();
                });
            },
            move |idx, _win, cx| {
                ent_hover.update(cx, |this, cx| {
                    if this.menu_bar.open_menu != Some(idx) {
                        this.menu_bar.hover_switch(idx);
                        this.open_submenu = None;
                        cx.notify();
                    }
                });
            },
            move |sub_idx, _win, cx| {
                ent_sub.update(cx, |this, cx| {
                    if this.open_submenu != sub_idx {
                        this.open_submenu = sub_idx;
                        cx.notify();
                    }
                });
            },
            move |m_idx, i_idx, _ev, win, cx| {
                let cmd = item_cmds
                    .get(m_idx)
                    .and_then(|v| v.get(i_idx))
                    .and_then(|c| c.clone());
                ent_sel.update(cx, |this, cx| {
                    if let Some(c) = cmd {
                        this.dispatch_cmd(c, win, cx);
                    } else {
                        this.menu_bar.close();
                        this.open_submenu = None;
                        cx.notify();
                    }
                });
            },
            move |m_idx, i_idx, s_idx, _ev, win, cx| {
                let cmd = sub_cmds
                    .get(m_idx)
                    .and_then(|v| v.get(i_idx))
                    .and_then(|v| v.get(s_idx))
                    .and_then(|c| c.clone());
                ent_subsel.update(cx, |this, cx| {
                    if let Some(c) = cmd {
                        this.dispatch_cmd(c, win, cx);
                    } else {
                        this.menu_bar.close();
                        this.open_submenu = None;
                        cx.notify();
                    }
                });
            },
        );

        let active_caret = if window.is_window_active() {
            self.active_caret_target()
        } else {
            None
        };
        self.caret_blink.ensure(active_caret.is_some(), cx);
        let caret_visible = active_caret.is_some() && self.caret_blink.is_visible();

        let toolbar_el = self.render_toolbar(
            pal,
            s,
            toolbar_h,
            active_caret == Some(CaretTarget::Search) && caret_visible,
            cx,
        );
        let sidebar_el = self.show_sidebar.then(|| {
            self.render_sidebar(pal, s, sidebar_w, body_h, all_count, pinned_count, trash_count, cx)
        });
        let list_el = self.render_note_list(pal, s, list_w, body_h, &filtered, cx);
        let workspace_x = sidebar_w + list_w;
        let workspace_y = menu_bar_h + toolbar_h;
        let workspace_w = (vp_w - workspace_x).max(240.0);
        let workspace_el = self.render_workspace(
            pal,
            s,
            workspace_x,
            workspace_y,
            workspace_w,
            body_h,
            active_caret == Some(CaretTarget::Editor) && caret_visible,
            window,
            cx,
        );
        let status_bar_el = self.render_status_bar(pal, s, status_bar_h, filtered.len());

        let ent_bd = cx.entity().clone();
        let backdrop = renku_menu_bar_backdrop(&self.theme, menu_open, move |_ev, _win, cx| {
            ent_bd.update(cx, |this, cx| {
                this.menu_bar.close();
                this.open_submenu = None;
                cx.notify();
            });
        });
        let context_menu_overlay = self.render_context_menu(vp_w, vp_h, cx);
        let dialog_overlay = self.render_new_folder_dialog(
            pal,
            s,
            active_caret == Some(CaretTarget::NewFolder) && caret_visible,
            cx,
        );
        let empty_trash_overlay = self.render_empty_trash_dialog(pal, s, cx);

        div()
            .size_full()
            .relative()
            .track_focus(&self.focus_handle)
            .bg(rgb(pal.bg))
            .text_color(rgb(pal.text))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(menu_bar_el)
            .child(toolbar_el)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .flex()
                    .overflow_hidden()
                    .children(sidebar_el)
                    .child(list_el)
                    .child(workspace_el),
            )
            .child(status_bar_el)
            .children(backdrop)
            .children(context_menu_overlay)
            .children(dialog_overlay)
            .children(empty_trash_overlay)
    }
}

impl NotesView {
    fn build_pane_scrollbar(
        &self,
        target: DragTarget,
        state: &ScrollBarState,
        height: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let m = self.theme.metrics();
        let arrow_count = if self.theme.double_arrows { 4.0 } else { 2.0 };
        let track_h = (height - arrow_count * m.scrollbar_breadth).max(m.min_knob_size);
        let (_, _, travel_px) =
            state.thumb_geometry(track_h, self.theme.proportional_scrollbar, m.min_knob_size);

        let e_step = cx.entity().clone();
        let e_page = cx.entity().clone();
        let e_thumb = cx.entity().clone();
        renku_vertical_scrollbar(
            &self.theme,
            state,
            height,
            move |delta, _win, cx| {
                e_step.update(cx, |this, cx| {
                    this.scroll_state_mut(target).scroll_by(delta);
                    cx.notify();
                });
            },
            move |delta, _win, cx| {
                e_page.update(cx, |this, cx| {
                    this.scroll_state_mut(target).scroll_by(delta);
                    cx.notify();
                });
            },
            move |ev, _win, cx| {
                let y = f32::from(ev.position.y);
                e_thumb.update(cx, |this, cx| {
                    this.scroll_state_mut(target).begin_drag(y);
                    this.active_drag = Some((target, travel_px.max(1.0)));
                    cx.notify();
                });
            },
        )
    }

    fn scroll_state_mut(&mut self, target: DragTarget) -> &mut ScrollBarState {
        match target {
            DragTarget::Sidebar => &mut self.sidebar_scroll,
            DragTarget::List => &mut self.list_scroll,
            DragTarget::Editor => &mut self.editor_scroll,
            DragTarget::Preview => &mut self.preview_scroll,
        }
    }

    fn active_caret_target(&self) -> Option<CaretTarget> {
        if self.confirm_empty_trash
            || self.menu_bar.open_menu.is_some()
            || self.context_menu.is_some()
        {
            return None;
        }
        if let Some(dlg) = &self.new_folder_dialog {
            return (!dlg.selected_all).then_some(CaretTarget::NewFolder);
        }
        if self.search_focused {
            return (!self.search_selected_all).then_some(CaretTarget::Search);
        }
        if self.view_mode != ViewMode::Preview
            && self.active_is_editable()
            && !self.editor.has_selection()
        {
            return Some(CaretTarget::Editor);
        }
        None
    }

    fn caret_width_px(s: f32) -> f32 {
        (1.5 * s).clamp(1.5, 2.0)
    }

    fn render_inline_caret(width_px: f32, height_px: f32, color: u32, visible: bool) -> gpui::Div {
        div()
            .flex_shrink_0()
            .w(px(width_px))
            .h(px(height_px))
            .when(visible, |d| d.bg(rgb(color)))
    }

    fn render_toolbar(
        &self,
        pal: NotesPalette,
        s: f32,
        bar_h: f32,
        search_caret_visible: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let ctrl_h = (28.0 * s).round();
        let search_w = (230.0 * s).round();
        let caret_w = Self::caret_width_px(s);
        let caret_h = (14.0 * s).round();
        let is_pinned = self.active_note.as_ref().is_some_and(|n| n.pinned);
        let can_pin = self
            .active_note
            .as_ref()
            .is_some_and(|n| !n.in_trash && !n.external);

        div()
            .w_full()
            .h(px(bar_h))
            .px(px((10.0 * s).round()))
            .bg(rgb(pal.toolbar_bg))
            .border_b_1()
            .border_color(rgb(pal.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px((8.0 * s).round()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px((8.0 * s).round()))
                    .child(
                        div()
                            .id("btn-new-note")
                            .h(px(ctrl_h))
                            .px(px((12.0 * s).round()))
                            .rounded(px((6.0 * s).round()))
                            .bg(rgb(pal.accent))
                            .text_color(rgb(0xFFFFFF))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_xs()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px((4.0 * s).round()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_transient_state();
                                this.create_new_note(cx);
                                cx.notify();
                            }))
                            .child(format!("+ {}", self.catalog.tr("New Note"))),
                    )
                    .child(
                        div()
                            .id("search-box")
                            .w(px(search_w))
                            .h(px(ctrl_h))
                            .px(px((8.0 * s).round()))
                            .rounded(px((6.0 * s).round()))
                            .bg(rgb(pal.input_bg))
                            .border_1()
                            .border_color(rgb(if self.search_focused {
                                pal.accent
                            } else {
                                pal.border
                            }))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px((4.0 * s).round()))
                            .overflow_hidden()
                            .cursor_text()
                            .text_xs()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.context_menu = None;
                                this.editor_selecting = false;
                                this.search_focused = true;
                                this.caret_blink.reset();
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .when(self.search_query.is_empty(), |row| {
                                        row.when(self.search_focused, |r| {
                                            r.child(
                                                Self::render_inline_caret(
                                                    caret_w,
                                                    caret_h,
                                                    pal.accent,
                                                    search_caret_visible,
                                                )
                                                .mr(px((1.0 * s).round())),
                                            )
                                        })
                                        .child(
                                            div()
                                                .min_w(px(0.0))
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_color(rgb(pal.muted))
                                                .child(
                                                    self.catalog
                                                        .tr("Search (Alt+F)…")
                                                        .to_string(),
                                                ),
                                        )
                                    })
                                    .when(!self.search_query.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .min_w(px(0.0))
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_color(rgb(pal.text))
                                                .when(
                                                    self.search_focused && self.search_selected_all,
                                                    |d| {
                                                        d.px(px((2.0 * s).round()))
                                                            .rounded(px((2.0 * s).round()))
                                                            .bg(rgb(pal.accent_soft))
                                                    },
                                                )
                                                .child(self.search_query.clone()),
                                        )
                                        .when(
                                            self.search_focused && !self.search_selected_all,
                                            |r| {
                                                r.child(
                                                    Self::render_inline_caret(
                                                        caret_w,
                                                        caret_h,
                                                        pal.accent,
                                                        search_caret_visible,
                                                    )
                                                    .ml(px((1.0 * s).round())),
                                                )
                                            },
                                        )
                                    }),
                            )
                            .when(!self.search_query.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("clear-search")
                                        .px(px((4.0 * s).round()))
                                        .cursor_pointer()
                                        .text_color(rgb(pal.muted))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.search_query.clear();
                                            this.list_scroll.offset = 0;
                                            cx.notify();
                                        }))
                                        .child("×"),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px((8.0 * s).round()))
                    .child(
                        div()
                            .h(px(ctrl_h))
                            .p(px((2.0 * s).round()))
                            .rounded(px((7.0 * s).round()))
                            .bg(rgb(pal.surface))
                            .border_1()
                            .border_color(rgb(pal.border))
                            .flex()
                            .items_center()
                            .gap(px((2.0 * s).round()))
                            .child(self.mode_segment(
                                "mode-edit",
                                self.catalog.tr("Edit"),
                                ViewMode::Edit,
                                pal,
                                s,
                                cx,
                            ))
                            .child(self.mode_segment(
                                "mode-split",
                                self.catalog.tr("Split"),
                                ViewMode::Split,
                                pal,
                                s,
                                cx,
                            ))
                            .child(self.mode_segment(
                                "mode-preview",
                                self.catalog.tr("Preview"),
                                ViewMode::Preview,
                                pal,
                                s,
                                cx,
                            )),
                    )
                    .when(can_pin, |d| {
                        d.child(
                            div()
                                .id("btn-pin")
                                .h(px(ctrl_h))
                                .px(px((10.0 * s).round()))
                                .rounded(px((6.0 * s).round()))
                                .border_1()
                                .border_color(rgb(if is_pinned { pal.accent } else { pal.border }))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_xs()
                                .text_color(rgb(if is_pinned { pal.accent } else { pal.text }))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.context_menu = None;
                                    this.toggle_active_pin(cx);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px((6.0 * s).round()))
                                        .child(
                                            div()
                                                .w(px((8.0 * s).round()))
                                                .h(px((8.0 * s).round()))
                                                .rounded_full()
                                                .border_1()
                                                .border_color(rgb(if is_pinned {
                                                    pal.accent
                                                } else {
                                                    pal.muted
                                                }))
                                                .when(is_pinned, |d| d.bg(rgb(pal.accent))),
                                        )
                                        .child(if is_pinned {
                                            self.catalog.tr("PinnedBadge").to_string()
                                        } else {
                                            self.catalog.tr("Pin").to_string()
                                        }),
                                )
                                .animated("pin-btn", Motion::snappy())
                                .bg(if is_pinned { pal.accent_soft } else { pal.surface }),
                        )
                    }),
            )
    }

    fn mode_segment(
        &self,
        id: &'static str,
        label: &str,
        mode: ViewMode,
        pal: NotesPalette,
        s: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.view_mode == mode;
        div()
            .id(id)
            .h_full()
            .px(px((10.0 * s).round()))
            .rounded(px((5.0 * s).round()))
            .bg(rgb(if active { pal.bg } else { pal.surface }))
            .text_color(rgb(if active { pal.text } else { pal.muted }))
            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
            .text_xs()
            .cursor_pointer()
            .flex()
            .items_center()
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.view_mode != mode {
                    this.clear_transient_state();
                    this.view_mode = mode;
                }
                cx.notify();
            }))
            .child(label.to_string())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_sidebar(
        &mut self,
        pal: NotesPalette,
        s: f32,
        width: f32,
        height: f32,
        all_count: usize,
        pinned_count: usize,
        trash_count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let row_h = (28.0 * s).round();
        let mut items: Vec<SidebarRow> = vec![
            SidebarRow::Header(self.catalog.tr("LIBRARY").to_string(), false),
            SidebarRow::Filter {
                id: "lib-all".to_string(),
                label: self.catalog.tr("All Notes").to_string(),
                count: all_count,
                filter: FolderFilter::AllNotes,
            },
            SidebarRow::Filter {
                id: "lib-pinned".to_string(),
                label: self.catalog.tr("Pinned").to_string(),
                count: pinned_count,
                filter: FolderFilter::Pinned,
            },
            SidebarRow::Filter {
                id: "lib-trash".to_string(),
                label: self.catalog.tr("Trash").to_string(),
                count: trash_count,
                filter: FolderFilter::Trash,
            },
            SidebarRow::Header(self.catalog.tr("FOLDERS").to_string(), true),
        ];
        for folder in &self.folders {
            let count = self
                .notes
                .iter()
                .filter(|n| !n.in_trash && n.folder.eq_ignore_ascii_case(folder))
                .count();
            items.push(SidebarRow::Filter {
                id: format!("folder-{folder}"),
                label: folder.clone(),
                count,
                filter: FolderFilter::Folder(folder.clone()),
            });
        }
        if !self.tags.is_empty() {
            items.push(SidebarRow::Header(
                self.catalog.tr("TAGS").to_string(),
                false,
            ));
            for (tag, count) in &self.tags {
                items.push(SidebarRow::Filter {
                    id: format!("tag-{tag}"),
                    label: format!("#{tag}"),
                    count: *count,
                    filter: FolderFilter::Tag(tag.clone()),
                });
            }
        }

        let pad_v = (12.0 * s).round();
        let row_step = row_h + (2.0 * s).round();
        let visible_rows = (((height - pad_v).max(row_h) / row_step).floor() as usize).max(1);
        self.sidebar_scroll.update_bounds(items.len(), visible_rows);
        let start = self.sidebar_scroll.offset;
        let end = (start + visible_rows + 1).min(items.len());
        let new_label = self.catalog.tr("New").to_string();

        let mut rows_el = Vec::new();
        for (i, item) in items[start..end].iter().enumerate() {
            match item {
                SidebarRow::Header(title, show_add) => {
                    let add_btn = (*show_add).then(|| {
                        div()
                            .id("btn-sidebar-new-folder")
                            .px(px((6.0 * s).round()))
                            .py(px((2.0 * s).round()))
                            .rounded(px((4.0 * s).round()))
                            .bg(rgb(pal.surface))
                            .text_color(rgb(pal.accent))
                            .text_xs()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_transient_state();
                                this.search_focused = false;
                                this.search_selected_all = false;
                                this.new_folder_dialog = Some(NewFolderDialog {
                                    name: String::new(),
                                    error: None,
                                    selected_all: false,
                                });
                                this.caret_blink.reset();
                                cx.notify();
                            }))
                            .child(format!("+ {new_label}"))
                    });
                    rows_el.push(
                        div()
                            .id(SharedString::from(format!("sb-hdr-{i}")))
                            .w_full()
                            .h(px(row_h))
                            .flex_shrink_0()
                            .px(px((10.0 * s).round()))
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(pal.muted))
                            .child(title.clone())
                            .children(add_btn),
                    );
                }
                SidebarRow::Filter {
                    id,
                    label,
                    count,
                    filter,
                } => {
                    let active = self.filter == *filter;
                    let filter_clone = filter.clone();
                    rows_el.push(
                        div()
                            .id(SharedString::from(id.clone()))
                            .w_full()
                            .h(px(row_h))
                            .flex_shrink_0()
                            .px(px((10.0 * s).round()))
                            .rounded(px((6.0 * s).round()))
                            .bg(rgb(if active {
                                pal.selected_bg
                            } else {
                                pal.sidebar_bg
                            }))
                            .text_color(rgb(if active { pal.accent } else { pal.text }))
                            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .text_xs()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px((6.0 * s).round()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.clear_transient_state();
                                this.filter = filter_clone.clone();
                                this.list_scroll.offset = 0;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(label.clone()),
                            )
                            .child(
                                div()
                                    .text_color(rgb(pal.muted))
                                    .flex_shrink_0()
                                    .child(count.to_string()),
                            ),
                    );
                }
            }
        }

        let scrollbar = self.build_pane_scrollbar(
            DragTarget::Sidebar,
            &self.sidebar_scroll,
            height,
            cx,
        );

        div()
            .id("notes-sidebar")
            .w(px(width))
            .h(px(height))
            .flex_shrink_0()
            .bg(rgb(pal.sidebar_bg))
            .border_r_1()
            .border_color(rgb(pal.border))
            .flex()
            .overflow_hidden()
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let d = scroll_delta_lines(&ev.delta);
                if d != 0 {
                    this.sidebar_scroll.scroll_by(d);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .p(px((6.0 * s).round()))
                    .flex()
                    .flex_col()
                    .gap(px((2.0 * s).round()))
                    .overflow_hidden()
                    .children(rows_el),
            )
            .child(scrollbar)
    }

    fn render_note_list(
        &mut self,
        pal: NotesPalette,
        s: f32,
        width: f32,
        height: f32,
        filtered: &[NoteMeta],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let show_trash_header = self.filter == FolderFilter::Trash && !filtered.is_empty();
        let trash_header_h = if show_trash_header {
            (34.0 * s).round()
        } else {
            0.0
        };
        let list_body_h = (height - trash_header_h).max(80.0);
        let card_h = (74.0 * s).round();
        let pad_v = (12.0 * s).round();
        let card_step = card_h + (2.0 * s).round();
        let visible_cards =
            (((list_body_h - pad_v).max(card_h) / card_step).floor() as usize).max(1);
        self.list_scroll.update_bounds(filtered.len(), visible_cards);
        let start = self.list_scroll.offset;
        let end = (start + visible_cards + 1).min(filtered.len());

        let trash_header = show_trash_header.then(|| {
            div()
                .w_full()
                .h(px(trash_header_h))
                .flex_shrink_0()
                .px(px((10.0 * s).round()))
                .bg(rgb(pal.trash_banner_bg))
                .border_b_1()
                .border_color(rgb(pal.border))
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(pal.danger))
                        .child(self.catalog.tr("Trash").to_string()),
                )
                .child(
                    div()
                        .id("btn-empty-trash-header")
                        .px(px((8.0 * s).round()))
                        .py(px((3.0 * s).round()))
                        .rounded(px((5.0 * s).round()))
                        .bg(rgb(pal.danger))
                        .text_color(rgb(0xFFFFFF))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.request_empty_trash();
                            cx.notify();
                        }))
                        .child(self.catalog.tr("Empty Trash").to_string()),
                )
        });

        let active_path = self.active_note.as_ref().map(|n| n.path.clone());
        let mut cards: Vec<gpui::AnyElement> = Vec::new();
        if filtered.is_empty() {
            cards.push(
                div()
                    .w_full()
                    .p(px((16.0 * s).round()))
                    .flex()
                    .flex_col()
                    .gap(px((6.0 * s).round()))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(pal.muted))
                            .child(self.catalog.tr("No notes yet").to_string()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(pal.muted))
                            .child(self.catalog.tr("Create your first note with Alt+N").to_string()),
                    )
                    .into_any_element(),
            );
        } else {
            for (idx, note) in filtered[start..end].iter().enumerate() {
                let selected = active_path.as_ref().is_some_and(|p| p == &note.path);
                let note_clone = note.clone();
                let note_rclick = note.clone();
                let date_str = format_epoch_short(note.modified_epoch);
                let title_display = truncate_ellipsis(&note.title, 28);
                let snippet_display = truncate_ellipsis(&note.snippet, 30);
                let is_note_pinned = note.pinned;
                let folder_badge = if !note.folder.is_empty() {
                    Some(note.folder.clone())
                } else {
                    None
                };

                cards.push(
                    div()
                        .id(SharedString::from(format!("note-card-{}", start + idx)))
                        .w_full()
                        .h(px(card_h))
                        .flex_shrink_0()
                        .px(px((10.0 * s).round()))
                        .py(px((8.0 * s).round()))
                        .rounded(px((6.0 * s).round()))
                        .bg(rgb(if selected {
                            pal.selected_bg
                        } else {
                            pal.list_bg
                        }))
                        .border_b_1()
                        .border_color(rgb(pal.border))
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .overflow_hidden()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.open_note_meta(note_clone.clone(), cx);
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if this
                                    .active_note
                                    .as_ref()
                                    .is_none_or(|a| a.path != note_rclick.path)
                                {
                                    this.open_note_meta(note_rclick.clone(), cx);
                                }
                                if this
                                    .active_note
                                    .as_ref()
                                    .is_some_and(|a| a.path == note_rclick.path)
                                {
                                    this.open_context_menu(
                                        f32::from(ev.position.x),
                                        f32::from(ev.position.y),
                                        ContextMenuTarget::NoteCard,
                                    );
                                }
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px((6.0 * s).round()))
                                .overflow_hidden()
                                .when(is_note_pinned, |d| {
                                    d.child(
                                        div()
                                            .w(px((7.0 * s).round()))
                                            .h(px((7.0 * s).round()))
                                            .rounded_full()
                                            .bg(rgb(pal.accent))
                                            .flex_shrink_0(),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(if selected { pal.accent } else { pal.text }))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(title_display),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .text_xs()
                                .text_color(rgb(pal.muted))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(if snippet_display.is_empty() {
                                    " ".to_string()
                                } else {
                                    snippet_display
                                }),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px((6.0 * s).round()))
                                .text_xs()
                                .text_color(rgb(pal.muted))
                                .child(date_str)
                                .children(folder_badge.map(|fb| {
                                    div()
                                        .px(px((5.0 * s).round()))
                                        .rounded(px((4.0 * s).round()))
                                        .bg(rgb(pal.surface))
                                        .text_color(rgb(pal.muted))
                                        .child(fb)
                                })),
                        )
                        .into_any_element(),
                );
            }
        }

        let scrollbar = self.build_pane_scrollbar(
            DragTarget::List,
            &self.list_scroll,
            list_body_h,
            cx,
        );

        div()
            .id("note-list-pane")
            .w(px(width))
            .h(px(height))
            .flex_shrink_0()
            .bg(rgb(pal.list_bg))
            .border_r_1()
            .border_color(rgb(pal.border))
            .flex()
            .flex_col()
            .overflow_hidden()
            .children(trash_header)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .flex()
                    .overflow_hidden()
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                        let d = scroll_delta_lines(&ev.delta);
                        if d != 0 {
                            this.list_scroll.scroll_by(d);
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .p(px((6.0 * s).round()))
                            .flex()
                            .flex_col()
                            .gap(px((2.0 * s).round()))
                            .overflow_hidden()
                            .children(cards),
                    )
                    .child(scrollbar),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_workspace(
        &mut self,
        pal: NotesPalette,
        s: f32,
        workspace_x: f32,
        workspace_y: f32,
        workspace_w: f32,
        height: f32,
        editor_caret_visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Some(note) = self.active_note.clone() else {
            return div()
                .flex_1()
                .min_w(px(0.0))
                .h(px(height))
                .bg(rgb(pal.bg))
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(rgb(pal.muted))
                .child(self.catalog.tr("Select a note or press Alt+N").to_string());
        };

        let banner_h = if note.in_trash {
            (36.0 * s).round()
        } else {
            0.0
        };
        let pane_h = (height - banner_h).max(120.0);

        let trash_banner = note.in_trash.then(|| {
            div()
                .w_full()
                .h(px(banner_h))
                .px(px((12.0 * s).round()))
                .bg(rgb(pal.trash_banner_bg))
                .border_b_1()
                .border_color(rgb(pal.border))
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .child(
                    div()
                        .text_color(rgb(pal.danger))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.catalog.tr("This note is in Trash").to_string()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px((6.0 * s).round()))
                        .child(
                            div()
                                .id("btn-restore-trash")
                                .px(px((10.0 * s).round()))
                                .py(px((4.0 * s).round()))
                                .rounded(px((5.0 * s).round()))
                                .bg(rgb(pal.accent))
                                .text_color(rgb(0xFFFFFF))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.restore_active_from_trash(cx);
                                    cx.notify();
                                }))
                                .child(self.catalog.tr("Restore").to_string()),
                        )
                        .child(
                            div()
                                .id("btn-empty-trash-banner")
                                .px(px((10.0 * s).round()))
                                .py(px((4.0 * s).round()))
                                .rounded(px((5.0 * s).round()))
                                .bg(rgb(pal.danger))
                                .text_color(rgb(0xFFFFFF))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_empty_trash();
                                    cx.notify();
                                }))
                                .child(self.catalog.tr("Empty Trash").to_string()),
                        ),
                )
        });

        let show_edit = matches!(self.view_mode, ViewMode::Edit | ViewMode::Split);
        let show_preview = matches!(self.view_mode, ViewMode::Preview | ViewMode::Split);
        let edit_w = if show_preview {
            (workspace_w / 2.0).floor()
        } else {
            workspace_w
        };

        let edit_pane = show_edit.then(|| {
            self.render_editor_pane(
                pal,
                s,
                workspace_x,
                workspace_y + banner_h,
                edit_w,
                pane_h,
                show_preview,
                !note.in_trash,
                editor_caret_visible,
                window,
                cx,
            )
        });
        let preview_pane = show_preview.then(|| {
            self.render_preview_pane(pal, s, pane_h, !note.in_trash, cx)
        });

        div()
            .flex_1()
            .min_w(px(0.0))
            .h(px(height))
            .bg(rgb(pal.bg))
            .flex()
            .flex_col()
            .overflow_hidden()
            .children(trash_banner)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .flex()
                    .overflow_hidden()
                    .children(edit_pane)
                    .children(preview_pane),
            )
    }

    fn ensure_editor_visual_rows(&mut self, wrap_cols: usize) {
        if self.editor_visual_rev != self.editor.rev || self.editor_visual_cols != wrap_cols {
            let mut rows = Vec::with_capacity(self.editor.lines.len());
            for (li, line) in self.editor.lines.iter().enumerate() {
                rows.extend(wrap_line_visual_rows(li, line, wrap_cols));
            }
            if rows.is_empty() {
                rows.extend(wrap_line_visual_rows(0, "", wrap_cols));
            }
            self.editor_visual_rows = rows;
            self.editor_visual_rev = self.editor.rev;
            self.editor_visual_cols = wrap_cols;
        }
    }

    fn fmt_chip_tooltip(&self, cmd: &NotesCmd) -> String {
        match cmd {
            NotesCmd::FormatBold => format!("{} (Alt+B)", self.catalog.tr("Bold")),
            NotesCmd::FormatItalic => format!("{} (Alt+I)", self.catalog.tr("Italic")),
            NotesCmd::FormatCode => format!("{} (Alt+K)", self.catalog.tr("Inline Code")),
            NotesCmd::FormatHeading => format!("{} (Alt+H)", self.catalog.tr("Heading")),
            NotesCmd::FormatChecklist => format!("{} (Alt+L)", self.catalog.tr("Checklist")),
            NotesCmd::FormatBullet => self.catalog.tr("Bullet List").to_string(),
            NotesCmd::FormatCodeBlock => self.catalog.tr("Code Block").to_string(),
            _ => String::new(),
        }
    }

    fn fmt_chip(
        &self,
        id: &'static str,
        label: &'static str,
        cmd: NotesCmd,
        pal: NotesPalette,
        s: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let bold = matches!(cmd, NotesCmd::FormatBold | NotesCmd::FormatHeading);
        let italic = matches!(cmd, NotesCmd::FormatItalic);
        let tooltip_theme = self.theme;
        let tooltip_text = self.fmt_chip_tooltip(&cmd);
        div()
            .id(id)
            .h(px((22.0 * s).round()))
            .px(px((7.0 * s).round()))
            .rounded(px((4.0 * s).round()))
            .bg(rgb(pal.surface))
            .text_color(rgb(pal.text))
            .when(bold, |d| d.font_weight(FontWeight::BOLD))
            .when(italic, |d| d.italic())
            .text_xs()
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |_window, cx| {
                let text = tooltip_text.clone();
                cx.new(move |_| NotesTooltip {
                    theme: tooltip_theme,
                    text,
                })
                .into()
            })
            .on_click(cx.listener(move |this, _, win, cx| {
                this.search_focused = false;
                this.dispatch_cmd(cmd.clone(), win, cx);
            }))
            .child(label)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_editor_pane(
        &mut self,
        pal: NotesPalette,
        s: f32,
        pane_x: f32,
        pane_y: f32,
        pane_w: f32,
        height: f32,
        has_right_border: bool,
        editable: bool,
        editor_caret_visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let fmt_bar_h = if editable { (30.0 * s).round() } else { 0.0 };
        let body_h = (height - fmt_bar_h).max(60.0);
        let line_h = (22.0 * s).round();
        let pad_x = (10.0 * s).round();
        let pad_y = (10.0 * s).round();
        let row_px = (8.0 * s).round();
        let gutter_w = (28.0 * s).round();
        let gap_x = (8.0 * s).round();
        let sb_w = self.theme.metrics().scrollbar_breadth;
        let text_area_w = (pane_w - sb_w - pad_x * 2.0 - row_px * 2.0 - gutter_w - gap_x).max(120.0);
        let font_px = (12.0 * s).round();
        let avg_char_w = (7.2 * s).max(7.0);
        let wrap_cols = ((text_area_w / avg_char_w).floor() as usize).clamp(24, 160);

        self.ensure_editor_visual_rows(wrap_cols);

        let inner_h = (body_h - pad_y * 2.0).max(line_h);
        let visible_rows = ((inner_h / line_h).floor() as usize).max(1);
        self.editor_scroll
            .update_bounds(self.editor_visual_rows.len(), visible_rows);
        if self.pending_scroll_to_cursor {
            self.pending_scroll_to_cursor = false;
            if let Some(vrow_idx) = self.cursor_visual_row_index() {
                self.editor_scroll.ensure_visible(vrow_idx);
            } else {
                self.editor_scroll.ensure_visible(self.editor.cursor_line);
            }
        }
        let start = self.editor_scroll.offset;
        let end = (start + visible_rows + 1).min(self.editor_visual_rows.len());

        let text_origin_x = pane_x + pad_x + row_px + gutter_w + gap_x;
        let body_origin_y = pane_y + fmt_bar_h + pad_y;
        self.editor_text_origin_x = text_origin_x;
        self.editor_body_origin_y = body_origin_y;
        self.editor_row_h = line_h;

        let base_font = window.text_style().font();
        let mut bold_font = base_font.clone();
        bold_font.weight = FontWeight::SEMIBOLD;

        let sel_range = self.editor.selection_range();
        let sel_bg = if self.theme.is_dark() {
            0xE89B3550
        } else {
            0xD982183C
        };

        let mut visible_shapes = Vec::with_capacity(end.saturating_sub(start));
        let mut line_els = Vec::with_capacity(end.saturating_sub(start));

        for (rel, vr) in self.editor_visual_rows[start..end].iter().enumerate() {
            let vrow_idx = start + rel;
            let line_idx = vr.line_idx;
            let is_heading = self
                .editor
                .lines
                .get(line_idx)
                .is_some_and(|l| is_atx_heading(l));
            let is_cursor_line = editable && !self.search_focused && line_idx == self.editor.cursor_line;

            let is_last_of_line = self
                .editor_visual_rows
                .get(vrow_idx + 1)
                .is_none_or(|nxt| nxt.line_idx != line_idx);
            let show_caret = is_cursor_line
                && self.editor.cursor_col >= vr.start_char
                && (self.editor.cursor_col < vr.end_char
                    || (self.editor.cursor_col == vr.end_char && is_last_of_line));

            let fg = if is_heading { pal.accent } else { pal.text };
            let run_font = if is_heading {
                bold_font.clone()
            } else {
                base_font.clone()
            };
            let shaped = window.text_system().shape_line(
                SharedString::from(vr.display_text.clone()),
                px(font_px),
                &[TextRun {
                    len: vr.display_text.len(),
                    font: run_font,
                    color: rgb(fg).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            );

            // Compute exact pixel selection highlight overlay behind unsplit text
            let sel_overlay = sel_range.and_then(|((sl, sc), (el, ec))| {
                if line_idx < sl || line_idx > el {
                    return None;
                }
                let row_sel_start = if line_idx == sl {
                    sc.max(vr.start_char)
                } else {
                    vr.start_char
                };
                let row_sel_end = if line_idx == el {
                    ec.min(vr.end_char)
                } else {
                    vr.end_char
                };
                let crosses_newline = line_idx < el && is_last_of_line;
                if row_sel_start > row_sel_end || (row_sel_start == row_sel_end && !crosses_newline)
                {
                    return None;
                }
                let x0 = f32::from(shaped.x_for_index(vr.display_byte_for_col(row_sel_start)));
                let x1 = f32::from(shaped.x_for_index(vr.display_byte_for_col(row_sel_end)))
                    + if crosses_newline { (6.0 * s).round() } else { 0.0 };
                let w = (x1 - x0).max(2.0);
                Some(
                    div()
                        .absolute()
                        .top(px((2.0 * s).round()))
                        .bottom(px((2.0 * s).round()))
                        .left(px(x0))
                        .w(px(w))
                        .rounded(px((2.0 * s).round()))
                        .bg(rgba(sel_bg)),
                )
            });

            // Compute exact zero-width absolute blinking caret overlay — ZERO text movement ever!
            let caret_overlay = (show_caret && editor_caret_visible).then(|| {
                let caret_byte = vr.display_byte_for_col(self.editor.cursor_col);
                let cx_px = f32::from(shaped.x_for_index(caret_byte));
                div()
                    .absolute()
                    .top(px((3.0 * s).round()))
                    .left(px(cx_px))
                    .w(px(Self::caret_width_px(s)))
                    .h(px((line_h - 6.0 * s).max(12.0)))
                    .bg(rgb(pal.accent))
            });

            visible_shapes.push((vr.clone(), shaped));
            let local_shape_idx = visible_shapes.len() - 1;
            let row_text = if vr.display_text.is_empty() {
                " ".to_string()
            } else {
                vr.display_text.clone()
            };
            let gutter_text = if vr.is_first {
                format!("{:>3}", line_idx + 1)
            } else {
                "   ".to_string()
            };

            line_els.push(
                div()
                    .id(SharedString::from(format!("ed-vrow-{vrow_idx}")))
                    .w_full()
                    .h(px(line_h))
                    .flex_shrink_0()
                    .px(px(row_px))
                    .rounded(px((4.0 * s).round()))
                    .bg(rgb(if is_cursor_line {
                        pal.active_line_bg
                    } else {
                        pal.bg
                    }))
                    .text_size(px(font_px))
                    .text_color(rgb(fg))
                    .when(is_heading, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .cursor_text()
                    .flex()
                    .items_center()
                    .gap(px(gap_x))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.context_menu = None;
                            this.search_focused = false;
                            this.selected_preview_block = None;
                            if let Some((vr_ref, sh_ref)) =
                                this.editor_visible_shapes.get(local_shape_idx)
                            {
                                let lx = (f32::from(ev.position.x) - this.editor_text_origin_x)
                                    .max(0.0);
                                let bi = sh_ref.closest_index_for_x(px(lx));
                                let col = vr_ref.col_for_display_byte(bi);
                                let target_line = vr_ref.line_idx;
                                if ev.click_count >= 2 {
                                    this.editor.select_word_at(target_line, col);
                                    this.editor_selecting = false;
                                } else {
                                    this.editor
                                        .set_cursor_ext(target_line, col, ev.modifiers.shift);
                                    this.editor_selecting = true;
                                }
                            }
                            this.caret_blink.reset();
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.search_focused = false;
                            this.open_context_menu(
                                f32::from(ev.position.x),
                                f32::from(ev.position.y),
                                ContextMenuTarget::Editor,
                            );
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .w(px(gutter_w))
                            .flex_shrink_0()
                            .text_color(rgb(pal.muted))
                            .child(gutter_text),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .children(sel_overlay)
                            .child(row_text)
                            .children(caret_overlay),
                    ),
            );
        }

        self.editor_visible_shapes = visible_shapes;

        let fmt_bar = editable.then(|| {
            div()
                .w_full()
                .h(px(fmt_bar_h))
                .flex_shrink_0()
                .px(px((10.0 * s).round()))
                .bg(rgb(pal.toolbar_bg))
                .border_b_1()
                .border_color(rgb(pal.border))
                .flex()
                .items_center()
                .gap(px((4.0 * s).round()))
                .child(self.fmt_chip("fmt-bold", "B", NotesCmd::FormatBold, pal, s, cx))
                .child(self.fmt_chip("fmt-italic", "I", NotesCmd::FormatItalic, pal, s, cx))
                .child(self.fmt_chip("fmt-code", "</>", NotesCmd::FormatCode, pal, s, cx))
                .child(self.fmt_chip("fmt-h2", "H2", NotesCmd::FormatHeading, pal, s, cx))
                .child(self.fmt_chip("fmt-chk", "[ ]", NotesCmd::FormatChecklist, pal, s, cx))
                .child(self.fmt_chip("fmt-ul", "•", NotesCmd::FormatBullet, pal, s, cx))
                .child(self.fmt_chip("fmt-blk", "```", NotesCmd::FormatCodeBlock, pal, s, cx))
        });

        let scrollbar = self.build_pane_scrollbar(
            DragTarget::Editor,
            &self.editor_scroll,
            body_h,
            cx,
        );

        div()
            .id("notes-editor-pane")
            .flex_1()
            .min_w(px(0.0))
            .h(px(height))
            .bg(rgb(pal.bg))
            .when(has_right_border, |d| {
                d.border_r_1().border_color(rgb(pal.border))
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            .children(fmt_bar)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .flex()
                    .overflow_hidden()
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                        let d = scroll_delta_lines(&ev.delta);
                        if d != 0 {
                            this.pending_scroll_to_cursor = false;
                            this.editor_scroll.scroll_by(d);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                            this.context_menu = None;
                            this.search_focused = false;
                            this.selected_preview_block = None;
                            let last_line = this.editor.lines.len().saturating_sub(1);
                            let last_col = this
                                .editor
                                .lines
                                .get(last_line)
                                .map_or(0, |l| l.chars().count());
                            this.editor
                                .set_cursor_ext(last_line, last_col, ev.modifiers.shift);
                            this.editor_selecting = false;
                            this.caret_blink.reset();
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                            this.search_focused = false;
                            this.open_context_menu(
                                f32::from(ev.position.x),
                                f32::from(ev.position.y),
                                ContextMenuTarget::Editor,
                            );
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .px(px(pad_x))
                            .py(px(pad_y))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .children(line_els),
                    )
                    .child(scrollbar),
            )
    }

    fn ensure_preview_blocks_cached(&mut self) {
        if self.cached_preview_rev != self.editor.rev {
            self.cached_preview_blocks = Arc::new(parse_markdown(&self.editor.text()));
            self.cached_preview_rev = self.editor.rev;
        }
    }

    fn render_preview_pane(
        &mut self,
        pal: NotesPalette,
        s: f32,
        height: f32,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.ensure_preview_blocks_cached();
        let blocks = Arc::clone(&self.cached_preview_blocks);
        let usable_h = (height - (32.0 * s).round()).max(64.0);
        // Compute realistic visible block budget from actual estimated block heights
        // so tall code blocks / multi-line paragraphs always scroll to the very bottom.
        let visible_blocks = estimate_visible_blocks(&blocks, self.preview_scroll.offset, usable_h, s);
        self.preview_scroll
            .update_bounds(blocks.len(), visible_blocks);
        let start = self.preview_scroll.offset;
        let end = (start + visible_blocks + 4).min(blocks.len());

        let copy_label = self.catalog.tr("Copy").to_string();
        let copied_toast = self.catalog.tr("Copied code block").to_string();

        let mut rendered_blocks: Vec<gpui::AnyElement> = Vec::new();
        for (idx, blk) in blocks[start..end].iter().enumerate() {
            let block_id = start + idx;
            let is_selected = self.selected_preview_block == Some(block_id);
            let block_inner: gpui::AnyElement = match blk {
                MdBlock::Heading { level, spans } => {
                    let font_px = match *level {
                        1 => (22.0 * s).round(),
                        2 => (17.0 * s).round(),
                        3 => (14.5 * s).round(),
                        _ => (13.0 * s).round(),
                    };
                    div()
                        .w_full()
                        .pb(px(if *level == 1 { (6.0 * s).round() } else { (2.0 * s).round() }))
                        .when(*level == 1, |d| d.border_b_1().border_color(rgb(pal.border)))
                        .text_size(px(font_px))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(pal.text))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px((4.0 * s).round()))
                        .gap_y(px((2.0 * s).round()))
                        .children(self.render_md_spans(block_id, spans, pal, s, false, cx))
                        .into_any_element()
                }
                MdBlock::Paragraph(spans) => div()
                    .w_full()
                    .text_sm()
                    .text_color(rgb(pal.text))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px((4.0 * s).round()))
                    .gap_y(px((3.0 * s).round()))
                    .children(self.render_md_spans(block_id, spans, pal, s, false, cx))
                    .into_any_element(),
                MdBlock::Checklist {
                    line_idx,
                    checked,
                    spans,
                } => {
                    let target_line = *line_idx;
                    let is_checked = *checked;
                    div()
                        .id(SharedString::from(format!("chk-{block_id}-{target_line}")))
                        .w_full()
                        .py(px((3.0 * s).round()))
                        .flex()
                        .items_start()
                        .gap(px((8.0 * s).round()))
                        .when(editable, |d| d.cursor_pointer())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.active_is_editable() {
                                return;
                            }
                            cx.stop_propagation();
                            this.context_menu = None;
                            this.search_focused = false;
                            this.selected_preview_block = None;
                            let current = this.editor.text();
                            if let Some(updated) = toggle_checklist_line(&current, target_line) {
                                this.editor.replace_content_preserving_undo(&updated);
                                this.schedule_autosave(cx);
                                cx.notify();
                            }
                        }))
                        .child(
                            div()
                                .mt(px((2.0 * s).round()))
                                .w(px((16.0 * s).round()))
                                .h(px((16.0 * s).round()))
                                .rounded(px((4.0 * s).round()))
                                .border_1()
                                .border_color(rgb(if is_checked { pal.ok } else { pal.accent }))
                                .bg(rgb(if is_checked { pal.ok } else { pal.input_bg }))
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .when(is_checked, |d| {
                                    d.child(
                                        div()
                                            .w(px((7.0 * s).round()))
                                            .h(px((7.0 * s).round()))
                                            .rounded(px((2.0 * s).round()))
                                            .bg(rgb(0xFFFFFF)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_sm()
                                .text_color(rgb(if is_checked { pal.muted } else { pal.text }))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_x(px((4.0 * s).round()))
                                .gap_y(px((2.0 * s).round()))
                                .children(self.render_md_spans(
                                    block_id,
                                    spans,
                                    pal,
                                    s,
                                    is_checked,
                                    cx,
                                )),
                        )
                        .into_any_element()
                }
                MdBlock::BulletItem(spans) => div()
                    .w_full()
                    .pl(px((8.0 * s).round()))
                    .flex()
                    .items_start()
                    .gap(px((8.0 * s).round()))
                    .text_sm()
                    .child(div().text_color(rgb(pal.accent)).child("•"))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px((4.0 * s).round()))
                            .gap_y(px((2.0 * s).round()))
                            .children(self.render_md_spans(block_id, spans, pal, s, false, cx)),
                    )
                    .into_any_element(),
                MdBlock::OrderedItem { number, spans } => div()
                    .w_full()
                    .pl(px((8.0 * s).round()))
                    .flex()
                    .items_start()
                    .gap(px((6.0 * s).round()))
                    .text_sm()
                    .child(
                        div()
                            .text_color(rgb(pal.accent))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{number}.")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px((4.0 * s).round()))
                            .gap_y(px((2.0 * s).round()))
                            .children(self.render_md_spans(block_id, spans, pal, s, false, cx)),
                    )
                    .into_any_element(),
                MdBlock::Quote(spans) => div()
                    .w_full()
                    .rounded(px((5.0 * s).round()))
                    .bg(rgb(pal.active_line_bg))
                    .flex()
                    .items_stretch()
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px((4.0 * s).round()))
                            .bg(rgb(pal.accent))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px((10.0 * s).round()))
                            .py(px((6.0 * s).round()))
                            .text_sm()
                            .text_color(rgb(pal.muted))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px((4.0 * s).round()))
                            .gap_y(px((2.0 * s).round()))
                            .children(self.render_md_spans(block_id, spans, pal, s, false, cx)),
                    )
                    .into_any_element(),
                MdBlock::CodeBlock { lang, code } => {
                    let code_copy = sanitize_multiline_text(code);
                    let toast_msg = copied_toast.clone();
                    let lang_label = if lang.is_empty() {
                        "code".to_string()
                    } else {
                        sanitize_display_text(lang)
                    };
                    let total_code_lines = code.lines().count();
                    let mut code_lines: Vec<String> = code
                        .lines()
                        .take(MAX_PREVIEW_CODE_LINES)
                        .map(sanitize_display_text)
                        .collect();
                    if total_code_lines > MAX_PREVIEW_CODE_LINES {
                        code_lines.push(format!(
                            "… ({} more lines)",
                            total_code_lines - MAX_PREVIEW_CODE_LINES
                        ));
                    }

                    div()
                        .w_full()
                        .rounded(px((8.0 * s).round()))
                        .bg(rgb(pal.code_bg))
                        .border_1()
                        .border_color(rgb(pal.border))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .w_full()
                                .flex_shrink_0()
                                .px(px((10.0 * s).round()))
                                .py(px((5.0 * s).round()))
                                .border_b_1()
                                .border_color(rgba(0xFFFFFF18))
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .child(div().text_color(rgb(0x98A0AE)).child(lang_label))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("copy-code-{block_id}")))
                                        .px(px((8.0 * s).round()))
                                        .py(px((2.0 * s).round()))
                                        .rounded(px((4.0 * s).round()))
                                        .bg(rgba(0xFFFFFF1A))
                                        .text_color(rgb(0xEEF1F6))
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                code_copy.clone(),
                                            ));
                                            this.set_toast_auto_clear(toast_msg.clone(), cx);
                                            cx.notify();
                                        }))
                                        .child(copy_label.clone()),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex_shrink_0()
                                .p(px((10.0 * s).round()))
                                .flex()
                                .flex_col()
                                .gap(px((2.0 * s).round()))
                                .text_xs()
                                .text_color(rgb(pal.code_fg))
                                .children(code_lines.into_iter().map(|cl| {
                                    div()
                                        .w_full()
                                        .flex_shrink_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(if cl.is_empty() {
                                            " ".to_string()
                                        } else {
                                            cl
                                        })
                                })),
                        )
                        .into_any_element()
                }
                MdBlock::Rule => div()
                    .w_full()
                    .h(px(1.0))
                    .my(px((6.0 * s).round()))
                    .bg(rgb(pal.border))
                    .into_any_element(),
            };

            let is_checklist = matches!(blk, MdBlock::Checklist { .. });
            rendered_blocks.push(
                div()
                    .id(SharedString::from(format!("pv-blk-{block_id}")))
                    .w_full()
                    .flex_shrink_0()
                    .rounded(px((6.0 * s).round()))
                    .px(px((4.0 * s).round()))
                    .py(px((2.0 * s).round()))
                    .when(is_selected, |d| {
                        d.bg(rgb(pal.accent_soft))
                            .border_1()
                            .border_color(rgb(pal.accent))
                    })
                    .when(!(is_checklist && editable), |d| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.context_menu = None;
                                this.search_focused = false;
                                this.editor.clear_selection();
                                this.selected_preview_block = Some(block_id);
                                cx.notify();
                            }),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.search_focused = false;
                            this.editor.clear_selection();
                            this.selected_preview_block = Some(block_id);
                            this.open_context_menu(
                                f32::from(ev.position.x),
                                f32::from(ev.position.y),
                                ContextMenuTarget::Preview,
                            );
                            cx.notify();
                        }),
                    )
                    .child(block_inner)
                    .into_any_element(),
            );
        }

        let scrollbar = self.build_pane_scrollbar(
            DragTarget::Preview,
            &self.preview_scroll,
            height,
            cx,
        );

        div()
            .id("notes-preview-pane")
            .flex_1()
            .min_w(px(0.0))
            .h(px(height))
            .bg(rgb(pal.bg))
            .flex()
            .overflow_hidden()
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let d = scroll_delta_lines(&ev.delta);
                if d != 0 {
                    this.preview_scroll.scroll_by(d);
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.context_menu = None;
                    this.search_focused = false;
                    this.selected_preview_block = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.search_focused = false;
                    this.selected_preview_block = None;
                    this.open_context_menu(
                        f32::from(ev.position.x),
                        f32::from(ev.position.y),
                        ContextMenuTarget::Preview,
                    );
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .px(px((16.0 * s).round()))
                    .py(px((14.0 * s).round()))
                    .flex()
                    .flex_col()
                    .gap(px((8.0 * s).round()))
                    .overflow_hidden()
                    .children(rendered_blocks),
            )
            .child(scrollbar)
    }

    fn render_md_spans(
        &self,
        block_id: usize,
        spans: &[MdSpan],
        pal: NotesPalette,
        s: f32,
        muted_strike: bool,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        use gpui::IntoElement;
        let mut out = Vec::with_capacity(spans.len().min(MAX_PREVIEW_SPANS_PER_BLOCK));
        for (i, sp) in spans.iter().enumerate() {
            if out.len() >= MAX_PREVIEW_SPANS_PER_BLOCK {
                out.push(
                    div()
                        .text_color(rgb(pal.muted))
                        .child("…")
                        .into_any_element(),
                );
                break;
            }
            match sp {
                MdSpan::Text(t) => {
                    let clean = sanitize_display_text(t);
                    for word in clean.split_whitespace() {
                        if out.len() >= MAX_PREVIEW_SPANS_PER_BLOCK {
                            break;
                        }
                        out.push(
                            div()
                                .when(muted_strike, |d| d.line_through())
                                .child(word.to_string())
                                .into_any_element(),
                        );
                    }
                }
                MdSpan::Bold(t) => {
                    let clean = sanitize_display_text(t);
                    for word in clean.split_whitespace() {
                        if out.len() >= MAX_PREVIEW_SPANS_PER_BLOCK {
                            break;
                        }
                        out.push(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .when(muted_strike, |d| d.line_through())
                                .child(word.to_string())
                                .into_any_element(),
                        );
                    }
                }
                MdSpan::Italic(t) => {
                    let clean = sanitize_display_text(t);
                    for word in clean.split_whitespace() {
                        if out.len() >= MAX_PREVIEW_SPANS_PER_BLOCK {
                            break;
                        }
                        out.push(
                            div()
                                .italic()
                                .when(muted_strike, |d| d.line_through())
                                .child(word.to_string())
                                .into_any_element(),
                        );
                    }
                }
                MdSpan::Code(t) => out.push(
                    div()
                        .px(px((5.0 * s).round()))
                        .py(px((1.0 * s).round()))
                        .rounded(px((4.0 * s).round()))
                        .bg(rgb(pal.inline_code_bg))
                        .text_color(rgb(pal.accent))
                        .text_xs()
                        .child(sanitize_display_text(t))
                        .into_any_element(),
                ),
                MdSpan::Strike(t) => {
                    let clean = sanitize_display_text(t);
                    for word in clean.split_whitespace() {
                        if out.len() >= MAX_PREVIEW_SPANS_PER_BLOCK {
                            break;
                        }
                        out.push(
                            div()
                                .line_through()
                                .text_color(rgb(pal.muted))
                                .child(word.to_string())
                                .into_any_element(),
                        );
                    }
                }
                MdSpan::Tag(t) => {
                    let clean_tag = sanitize_display_text(t);
                    let tag_key = clean_tag.trim_start_matches('#').to_ascii_lowercase();
                    out.push(
                        div()
                            .id(SharedString::from(format!(
                                "inline-tag-{block_id}-{i}-{tag_key}"
                            )))
                            .px(px((6.0 * s).round()))
                            .py(px((1.0 * s).round()))
                            .rounded(px((10.0 * s).round()))
                            .bg(rgb(pal.tag_bg))
                            .text_color(rgb(pal.tag_fg))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.clear_transient_state();
                                this.filter = FolderFilter::Tag(tag_key.clone());
                                this.list_scroll.offset = 0;
                                cx.notify();
                            }))
                            .child(clean_tag)
                            .into_any_element(),
                    );
                }
                MdSpan::Link { label, url } => {
                    let clean_label = sanitize_display_text(label);
                    if is_safe_link_url(url) {
                        let link_url = url.trim().to_string();
                        out.push(
                            div()
                                .id(SharedString::from(format!("md-link-{block_id}-{i}")))
                                .text_color(rgb(pal.tag_fg))
                                .underline()
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_markdown_link(&link_url, cx);
                                    cx.notify();
                                }))
                                .child(clean_label)
                                .into_any_element(),
                        );
                    } else {
                        out.push(
                            div()
                                .text_color(rgb(pal.muted))
                                .child(clean_label)
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        out
    }

    fn render_status_bar(
        &mut self,
        pal: NotesPalette,
        s: f32,
        bar_h: f32,
        visible_notes: usize,
    ) -> impl IntoElement + use<> {
        if self.cached_word_counts.0 != Some(self.editor.rev) {
            let (w, c) = self.editor.word_and_char_counts();
            self.cached_word_counts = (Some(self.editor.rev), w, c);
        }
        let (_, words, chars) = self.cached_word_counts;
        let save_status = if self.saving_in_flight > 0 || self.editor.dirty {
            self.catalog.tr("Unsaved changes")
        } else {
            self.catalog.tr("Saved")
        };
        let location_label = |note: &NoteMeta| -> String {
            let fname = note
                .path
                .file_name()
                .map(|n| sanitize_display_text(&n.to_string_lossy()))
                .unwrap_or_else(|| sanitize_display_text(&note.path.display().to_string()));
            if note.external {
                sanitize_display_text(&note.path.display().to_string())
            } else if !note.folder.is_empty() {
                format!("{} / {fname}", sanitize_display_text(&note.folder))
            } else {
                fname
            }
        };
        let left_text = match (&self.status_toast, &self.active_note) {
            (Some((toast, _)), Some(note)) => format!("{toast}  ·  {}", location_label(note)),
            (Some((toast, _)), None) => toast.clone(),
            (None, Some(note)) => format!("{save_status}  ·  {}", location_label(note)),
            (None, None) => save_status.to_string(),
        };
        let notes_unit = if visible_notes == 1 {
            self.catalog.tr("note")
        } else {
            self.catalog.tr("notes")
        };
        let right_text = format!(
            "{visible_notes} {notes_unit}  ·  {words} {}  ·  {chars} {}",
            self.catalog.tr("words"),
            self.catalog.tr("chars")
        );

        div()
            .w_full()
            .h(px(bar_h))
            .px(px((12.0 * s).round()))
            .bg(rgb(pal.toolbar_bg))
            .border_t_1()
            .border_color(rgb(pal.border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px((12.0 * s).round()))
            .text_xs()
            .text_color(rgb(pal.muted))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(left_text),
            )
            .child(div().flex_shrink_0().child(right_text))
    }

    fn render_context_menu(
        &self,
        vp_w: f32,
        vp_h: f32,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let cm = self.context_menu?;
        let editable = self.active_is_editable();
        let has_note = self.active_note.is_some();
        let note_in_trash = self.active_note.as_ref().is_some_and(|n| n.in_trash);
        let note_pinned = self.active_note.as_ref().is_some_and(|n| n.pinned);
        let note_external = self.active_note.as_ref().is_some_and(|n| n.external);
        let has_sel = self.editor.has_selection();

        let entries: Vec<(MenuItem, Option<NotesCmd>)> = match cm.target {
            ContextMenuTarget::Editor => vec![
                (
                    MenuItem::action(self.catalog.tr("Cut"))
                        .with_shortcut("Alt+X")
                        .with_enabled(editable && has_sel),
                    Some(NotesCmd::Cut),
                ),
                (
                    MenuItem::action(self.catalog.tr("Copy"))
                        .with_shortcut("Alt+C")
                        .with_enabled(has_note),
                    Some(NotesCmd::Copy),
                ),
                (
                    MenuItem::action(self.catalog.tr("Paste"))
                        .with_shortcut("Alt+V")
                        .with_enabled(editable),
                    Some(NotesCmd::Paste),
                ),
                (
                    MenuItem::action(self.catalog.tr("Select All"))
                        .with_shortcut("Alt+A")
                        .with_enabled(editable),
                    Some(NotesCmd::SelectAll),
                ),
                (MenuItem::Separator, None),
                (
                    MenuItem::action(self.catalog.tr("Bold"))
                        .with_shortcut("Alt+B")
                        .with_enabled(editable),
                    Some(NotesCmd::FormatBold),
                ),
                (
                    MenuItem::action(self.catalog.tr("Italic"))
                        .with_shortcut("Alt+I")
                        .with_enabled(editable),
                    Some(NotesCmd::FormatItalic),
                ),
                (
                    MenuItem::action(self.catalog.tr("Inline Code"))
                        .with_shortcut("Alt+K")
                        .with_enabled(editable),
                    Some(NotesCmd::FormatCode),
                ),
                (
                    MenuItem::action(self.catalog.tr("Checklist"))
                        .with_shortcut("Alt+L")
                        .with_enabled(editable),
                    Some(NotesCmd::FormatChecklist),
                ),
                (
                    MenuItem::action(self.catalog.tr("Code Block")).with_enabled(editable),
                    Some(NotesCmd::FormatCodeBlock),
                ),
                (MenuItem::Separator, None),
                (
                    MenuItem::action(self.catalog.tr("Undo"))
                        .with_shortcut("Alt+Z")
                        .with_enabled(editable && self.editor.can_undo()),
                    Some(NotesCmd::Undo),
                ),
                (
                    MenuItem::action(self.catalog.tr("Redo"))
                        .with_shortcut("Alt+Y")
                        .with_enabled(editable && self.editor.can_redo()),
                    Some(NotesCmd::Redo),
                ),
            ],
            ContextMenuTarget::Preview => vec![
                (
                    MenuItem::action(self.catalog.tr("Copy"))
                        .with_shortcut("Alt+C")
                        .with_enabled(has_note),
                    Some(NotesCmd::Copy),
                ),
                (
                    MenuItem::action(self.catalog.tr("Copy Note")).with_enabled(has_note),
                    Some(NotesCmd::CopyNote),
                ),
                (
                    MenuItem::action(self.catalog.tr("Copy as HTML")).with_enabled(has_note),
                    Some(NotesCmd::CopyAsHtml),
                ),
                (MenuItem::Separator, None),
                (
                    MenuItem::action(self.catalog.tr("Edit Mode")).with_shortcut("Alt+1"),
                    Some(NotesCmd::SetViewMode(ViewMode::Edit)),
                ),
                (
                    MenuItem::action(self.catalog.tr("Split Mode")).with_shortcut("Alt+2"),
                    Some(NotesCmd::SetViewMode(ViewMode::Split)),
                ),
                (MenuItem::Separator, None),
                (
                    MenuItem::action(self.catalog.tr("Print…"))
                        .with_shortcut("Alt+P")
                        .with_enabled(has_note && !self.printing),
                    Some(NotesCmd::Print),
                ),
            ],
            ContextMenuTarget::NoteCard => vec![
                (
                    MenuItem::action(if note_pinned {
                        self.catalog.tr("Unpin Note")
                    } else {
                        self.catalog.tr("Pin Note")
                    })
                    .with_enabled(editable && !note_external),
                    Some(NotesCmd::TogglePin),
                ),
                (
                    MenuItem::action(self.catalog.tr("Duplicate Note"))
                        .with_enabled(editable && !note_external),
                    Some(NotesCmd::DuplicateNote),
                ),
                (MenuItem::Separator, None),
                (
                    MenuItem::action(self.catalog.tr("Export as HTML…")).with_enabled(has_note),
                    Some(NotesCmd::ExportHtml),
                ),
                (
                    MenuItem::action(self.catalog.tr("Export as Markdown…")).with_enabled(has_note),
                    Some(NotesCmd::ExportMarkdown),
                ),
                (MenuItem::Separator, None),
                (
                    if note_in_trash {
                        MenuItem::action(self.catalog.tr("Restore Note")).with_enabled(has_note)
                    } else {
                        MenuItem::action(self.catalog.tr("Move to Trash"))
                            .with_shortcut("Alt+Backspace")
                            .with_enabled(has_note && !note_external)
                    },
                    Some(if note_in_trash {
                        NotesCmd::RestoreFromTrash
                    } else {
                        NotesCmd::MoveToTrash
                    }),
                ),
            ],
        };

        let items: Vec<MenuItem> = entries.iter().map(|(it, _)| it.clone()).collect();
        let cmds: Vec<Option<NotesCmd>> = entries.into_iter().map(|(_, c)| c).collect();
        let m = self.theme.metrics();
        let menu_w = menu_dropdown_width(&self.theme, &items, 190.0);
        let item_h = (m.plain_font + 10.0).ceil();
        let est_h: f32 = items
            .iter()
            .map(|it| match it {
                MenuItem::Separator => 7.0,
                _ => item_h,
            })
            .sum::<f32>()
            + 10.0;
        let left = cm.x.clamp(8.0, (vp_w - menu_w - 8.0).max(8.0));
        let top = cm.y.clamp(8.0, (vp_h - est_h - 8.0).max(8.0));

        let ent_sel = cx.entity().clone();
        let popup = renku_popup_menu_items(&self.theme, &items, None, menu_w, move |idx, _ev, win, cx| {
            let cmd = cmds.get(idx).and_then(|c| c.clone());
            ent_sel.update(cx, |this, cx| {
                if let Some(c) = cmd {
                    this.dispatch_cmd(c, win, cx);
                } else {
                    this.context_menu = None;
                    cx.notify();
                }
            });
        });

        Some(
            div()
                .id("notes-context-menu-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .child(div().absolute().left(px(left)).top(px(top)).child(popup)),
        )
    }

    fn render_new_folder_dialog(
        &self,
        pal: NotesPalette,
        s: f32,
        caret_visible: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let dlg = self.new_folder_dialog.as_ref()?;
        let caret_w = Self::caret_width_px(s);
        let caret_h = (16.0 * s).round();
        let body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px((8.0 * s).round()))
            .child(
                div()
                    .w_full()
                    .h(px((32.0 * s).round()))
                    .px(px((10.0 * s).round()))
                    .rounded(px((6.0 * s).round()))
                    .bg(rgb(pal.input_bg))
                    .border_1()
                    .border_color(rgb(if dlg.error.is_some() {
                        pal.danger
                    } else {
                        pal.accent
                    }))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .text_sm()
                    .when(dlg.name.is_empty(), |row| {
                        row.child(
                            Self::render_inline_caret(caret_w, caret_h, pal.accent, caret_visible)
                                .mr(px((1.0 * s).round())),
                        )
                        .child(
                            div()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(rgb(pal.muted))
                                .child(self.catalog.tr("Folder name…").to_string()),
                        )
                    })
                    .when(!dlg.name.is_empty(), |row| {
                        row.child(
                            div()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(rgb(pal.text))
                                .when(dlg.selected_all, |d| {
                                    d.px(px((2.0 * s).round()))
                                        .rounded(px((2.0 * s).round()))
                                        .bg(rgb(pal.accent_soft))
                                })
                                .child(dlg.name.clone()),
                        )
                        .when(!dlg.selected_all, |r| {
                            r.child(
                                Self::render_inline_caret(
                                    caret_w,
                                    caret_h,
                                    pal.accent,
                                    caret_visible,
                                )
                                .ml(px((1.0 * s).round())),
                            )
                        })
                    }),
            )
            .children(dlg.error.as_ref().map(|err| {
                div()
                    .text_xs()
                    .text_color(rgb(pal.danger))
                    .child(err.clone())
            }));

        let spec = DialogSpec::new(self.catalog.tr("Create Folder"))
            .subtitle(self.catalog.tr("Enter a name for the new folder"))
            .action(DialogAction::standard(self.catalog.tr("Cancel")))
            .action(DialogAction::primary(self.catalog.tr("Create")));

        let ent = cx.entity().clone();
        Some(renku_dialog_modal_animated(
            "new-folder-modal",
            &self.theme,
            &spec,
            body,
            move |action_idx, _ev, _win, cx| {
                ent.update(cx, |this, cx| {
                    if action_idx == 1 {
                        this.confirm_new_folder_dialog(cx);
                    } else {
                        this.new_folder_dialog = None;
                    }
                    cx.notify();
                });
            },
        ))
    }

    fn empty_trash_dialog_spec(&self) -> DialogSpec {
        DialogSpec::new(self.catalog.tr("Empty Trash?"))
            .action(DialogAction::default_action(self.catalog.tr("Cancel")))
            .action(DialogAction::standard(self.catalog.tr("Empty Trash")))
    }

    fn render_empty_trash_dialog(
        &self,
        pal: NotesPalette,
        s: f32,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if !self.confirm_empty_trash {
            return None;
        }
        let trash_count = self.notes.iter().filter(|n| n.in_trash).count();
        let unit = if trash_count == 1 {
            self.catalog.tr("note")
        } else {
            self.catalog.tr("notes")
        };
        let body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px((6.0 * s).round()))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(pal.danger))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{trash_count} {unit}")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(pal.muted))
                    .child(
                        self.catalog
                            .tr("Permanently delete all notes in Trash? This cannot be undone.")
                            .to_string(),
                    ),
            );

        let spec = self.empty_trash_dialog_spec();

        let ent = cx.entity().clone();
        Some(renku_dialog_modal_animated(
            "confirm-empty-trash-modal",
            &self.theme,
            &spec,
            body,
            move |action_idx, _ev, _win, cx| {
                ent.update(cx, |this, cx| {
                    if action_idx == 1 {
                        this.confirm_empty_trash_action(cx);
                    } else {
                        this.cancel_empty_trash();
                    }
                    cx.notify();
                });
            },
        ))
    }
}

fn is_cmd_modifier_for_os(mods: gpui::Modifiers, is_haiku: bool) -> bool {
    if is_haiku {
        mods.platform || mods.control
    } else {
        mods.alt || mods.control || mods.platform
    }
}

fn is_cmd_modifier(mods: gpui::Modifiers) -> bool {
    is_cmd_modifier_for_os(mods, cfg!(target_os = "haiku"))
}

fn spawn_open_url(url: &str) -> bool {
    if !is_safe_link_url(url) {
        return false;
    }
    let candidates = [Path::new("/boot/system/bin/open"), Path::new("/bin/open")];
    for bin in candidates {
        if is_regular_file_nofollow(bin) {
            return std::process::Command::new(bin)
                .arg(url)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok();
        }
    }
    false
}

enum SidebarRow {
    Header(String, bool),
    Filter {
        id: String,
        label: String,
        count: usize,
        filter: FolderFilter,
    },
}

fn truncate_ellipsis(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars || max_chars < 4 {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

fn estimate_block_height_px(blk: &MdBlock, s: f32) -> f32 {
    let gap = (10.0 * s).round();
    match blk {
        MdBlock::Heading { level, .. } => {
            let h = if *level == 1 { 42.0 } else { 32.0 };
            (h * s).round() + gap
        }
        MdBlock::CodeBlock { code, .. } => {
            let lines = code.lines().count().clamp(1, MAX_PREVIEW_CODE_LINES) as f32;
            ((48.0 + lines * 18.0) * s).round() + gap
        }
        MdBlock::Paragraph(spans)
        | MdBlock::Checklist { spans, .. }
        | MdBlock::BulletItem(spans)
        | MdBlock::OrderedItem { spans, .. }
        | MdBlock::Quote(spans) => {
            let approx_chars: usize = spans
                .iter()
                .map(|sp| match sp {
                    MdSpan::Text(t)
                    | MdSpan::Bold(t)
                    | MdSpan::Italic(t)
                    | MdSpan::Code(t)
                    | MdSpan::Strike(t)
                    | MdSpan::Tag(t) => t.chars().count(),
                    MdSpan::Link { label, .. } => label.chars().count(),
                })
                .sum();
            let est_lines = (approx_chars / 48).max(1) as f32;
            ((12.0 + est_lines * 22.0) * s).round() + gap
        }
        MdBlock::Rule => (14.0 * s).round() + gap,
    }
}

fn estimate_visible_blocks(blocks: &[MdBlock], offset: usize, usable_h: f32, s: f32) -> usize {
    if blocks.is_empty() {
        return 1;
    }
    let start = offset.min(blocks.len().saturating_sub(1));
    let mut acc = 0.0f32;
    let mut count = 0usize;
    for blk in &blocks[start..] {
        let bh = estimate_block_height_px(blk, s);
        if count > 0 && acc + bh > usable_h {
            break;
        }
        acc += bh;
        count += 1;
    }
    count.max(1)
}

fn is_atx_heading(line: &str) -> bool {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ')
}

fn scroll_delta_lines(delta: &ScrollDelta) -> isize {
    match delta {
        ScrollDelta::Lines(pt) => {
            let y = -pt.y;
            if !y.is_finite() {
                return 0;
            }
            let clamped = y.clamp(-100.0, 100.0);
            if clamped > 0.0 {
                (clamped.ceil() as isize).max(1).saturating_mul(2)
            } else if clamped < 0.0 {
                (clamped.floor() as isize).min(-1).saturating_mul(2)
            } else {
                0
            }
        }
        ScrollDelta::Pixels(pt) => {
            let y = -f32::from(pt.y);
            if !y.is_finite() {
                return 0;
            }
            if y > 2.0 {
                2
            } else if y < -2.0 {
                -2
            } else {
                0
            }
        }
    }
}

fn safe_panel_title(title: &str) -> String {
    let clean = sanitize_display_text(title);
    let trimmed = clean.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        "Notes".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn is_valid_panel_output(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|c| matches!(c, Component::ParentDir))
}

fn run_open_filepanel(title: &str, default_dir: &Path) -> Option<PathBuf> {
    let bin = Path::new("/boot/system/bin/filepanel");
    if !is_regular_file_nofollow(bin) {
        return None;
    }
    let out = std::process::Command::new(bin)
        .arg("-l")
        .arg("-1")
        .arg("-k")
        .arg("f")
        .arg("-t")
        .arg(safe_panel_title(title))
        .arg("-d")
        .arg(default_dir)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let first = raw.lines().next()?;
    if first.is_empty() {
        return None;
    }
    let p = PathBuf::from(first);
    if is_valid_panel_output(&p) && is_regular_file_nofollow(&p) {
        Some(p)
    } else {
        None
    }
}

fn run_save_filepanel(title: &str, default_name: &str) -> Option<PathBuf> {
    let bin = Path::new("/boot/system/bin/filepanel");
    if !is_regular_file_nofollow(bin) {
        return None;
    }
    let desktop = user_home_dir("/boot/home").join("Desktop");
    let out = std::process::Command::new(bin)
        .arg("-s")
        .arg("-t")
        .arg(safe_panel_title(title))
        .arg("-d")
        .arg(&desktop)
        .arg("-n")
        .arg(default_name)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let first = raw.lines().next()?;
    if first.is_empty() {
        return None;
    }
    let p = PathBuf::from(first);
    if is_valid_panel_output(&p) {
        Some(p)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    #[test]
    fn scroll_delta_handles_nan_and_bounds() {
        assert_eq!(scroll_delta_lines(&ScrollDelta::Lines(point(0.0, f32::NAN))), 0);
        assert_eq!(scroll_delta_lines(&ScrollDelta::Lines(point(0.0, -1.0))), 2);
        assert_eq!(scroll_delta_lines(&ScrollDelta::Lines(point(0.0, 1.0))), -2);
        assert_eq!(safe_panel_title("-evil"), "Notes");
        assert!(is_valid_panel_output(Path::new("/boot/home/Notes/a.md")));
        assert!(!is_valid_panel_output(Path::new("/boot/home/../etc/passwd")));
        assert!(is_atx_heading("# Title"));
        assert!(is_atx_heading("### Section"));
        assert!(!is_atx_heading("#welcome #renku"));

        // Tall multi-code-block notes must compute visible_blocks < total so scrolling works
        let tall_code = "fn a() {}\n".repeat(15);
        let blocks: Vec<MdBlock> = (0..8)
            .map(|_| MdBlock::CodeBlock {
                lang: "rust".to_string(),
                code: tall_code.clone(),
            })
            .collect();
        let vis = estimate_visible_blocks(&blocks, 0, 500.0, 1.0);
        assert!(vis < blocks.len());

        // Multiline sanitization strips ANSI CSI/OSC and BiDi while keeping tabs/newlines
        assert_eq!(
            sanitize_multiline_text("line1\n\t\x1b[31m\u{202E}line2\x1b[0m"),
            "line1\n\tline2"
        );
        assert_eq!(truncate_ellipsis("short", 10), "short");
        assert_eq!(truncate_ellipsis("abcdefghij", 6), "abcde…");
    }

    use gpui::{
        Application, Bounds, Keystroke, Modifiers, PlatformInput, Point, WindowBounds,
        WindowOptions, size,
    };
    use gpui_renku::RenkuPlatform;

    fn mouse_down(button: MouseButton, x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: Point::new(px(x), px(y)),
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        })
    }

    fn mouse_up(button: MouseButton, x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseUp(MouseUpEvent {
            button,
            position: Point::new(px(x), px(y)),
            modifiers: Modifiers::default(),
            click_count: 1,
        })
    }

    fn key_down(key: &str) -> PlatformInput {
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke {
                modifiers: Modifiers::default(),
                key: key.to_string(),
                key_char: None,
            },
            is_held: false,
            prefer_character_input: false,
        })
    }

    fn key_char(ch: &str) -> PlatformInput {
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke {
                modifiers: Modifiers::default(),
                key: ch.to_string(),
                key_char: Some(ch.to_string()),
            },
            is_held: false,
            prefer_character_input: false,
        })
    }

    fn cmd_key(key: &str, shift: bool) -> PlatformInput {
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke {
                modifiers: Modifiers {
                    alt: true,
                    shift,
                    ..Default::default()
                },
                key: key.to_string(),
                key_char: None,
            },
            is_held: false,
            prefer_character_input: false,
        })
    }

    fn click_at(
        cx: &mut gpui::AsyncApp,
        win: gpui::AnyWindowHandle,
        x: f32,
        y: f32,
    ) {
        let _ = cx.update_window(win, |_, window, cx| {
            window.dispatch_event(mouse_down(MouseButton::Left, x, y), cx);
            window.dispatch_event(mouse_up(MouseButton::Left, x, y), cx);
        });
    }

    fn make_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "renku_notes_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn headless_note_crud_formatting_pin_trash_restore_and_empty_trash_confirmation() {
        let tmp = make_test_dir("crud_trash");
        std::fs::write(tmp.join("Seed.md"), "# Seed Note\nInitial body\n").unwrap();

        let platform = RenkuPlatform::new_headless_software(2);
        let vault = tmp.clone();
        let tmp_check = tmp.clone();
        let passed = std::rc::Rc::new(std::cell::Cell::new(false));
        let passed_app = passed.clone();

        Application::with_platform(platform).run(move |cx| {
            let bounds = Bounds::centered(None, size(px(1140.0), px(720.0)), cx);
            let passed_win = passed_app.clone();
            let open_task = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    ..Default::default()
                },
                move |window, cx| {
                    let theme = HaikuTheme::light();
                    let catalog = Catalog::load_for_locale(Some("en"));
                    let cfg = NotesLaunchConfig {
                        vault_dir: vault,
                        initial_file: None,
                        initial_view: ViewMode::Split,
                        e2e_actions_path: None,
                        headless: true,
                    };
                    cx.new(|cx| NotesView::new(theme, catalog, cfg, window, cx))
                },
            );

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let any_win: gpui::AnyWindowHandle = handle.into();
                let draw = |cx: &mut gpui::AsyncApp| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        let _ = window.draw(cx);
                    });
                };
                let dispatch = |cx: &mut gpui::AsyncApp, ev: PlatformInput| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        window.dispatch_event(ev, cx);
                    });
                };

                let menu_h = renku_menu_bar_height(&HaikuTheme::light());
                draw(cx);

                // 1. New Note via Alt+N
                dispatch(cx, cmd_key("n", false));
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(view.notes.len(), 2);
                });

                // 2. New Note via clicking btn-new-note in toolbar
                draw(cx);
                click_at(cx, any_win, 48.0, menu_h + 21.0);
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(view.notes.len(), 3, "btn-new-note click should create a note");
                });

                // 3. Type Markdown and exercise all 7 formatting actions (shortcuts + toolbar chips)
                dispatch(cx, key_down("enter"));
                for ch in ["H", "i"] {
                    dispatch(cx, key_char(ch));
                }
                dispatch(cx, key_down("enter"));
                dispatch(cx, cmd_key("b", false)); // Bold (selects "bold")
                dispatch(cx, key_down("end"));
                dispatch(cx, key_down("enter"));
                dispatch(cx, cmd_key("i", false)); // Italic (selects "italic")
                dispatch(cx, key_down("end"));
                dispatch(cx, key_down("enter"));
                dispatch(cx, cmd_key("k", false)); // Inline Code (selects "code")
                dispatch(cx, key_down("end"));
                dispatch(cx, key_down("enter"));
                dispatch(cx, cmd_key("h", false)); // Heading H2
                dispatch(cx, key_char("S"));
                dispatch(cx, key_down("enter"));
                dispatch(cx, cmd_key("l", false)); // Checklist
                dispatch(cx, key_char("T"));
                dispatch(cx, key_down("enter"));
                let _ = handle.update(cx, |view, win, cx| {
                    // Smart enter continued checklist "- [ ] "; clear line before bullet
                    view.editor.lines[view.editor.cursor_line].clear();
                    view.editor.cursor_col = 0;
                    view.dispatch_cmd(NotesCmd::FormatBullet, win, cx);
                    view.editor.insert_str("Item");
                    view.editor.insert_newline_smart();
                    view.editor.lines[view.editor.cursor_line].clear();
                    view.editor.cursor_col = 0;
                    view.dispatch_cmd(NotesCmd::FormatCodeBlock, win, cx);
                    assert!(view.flush_active_save_sync().is_ok());
                });
                let active_path = handle
                    .update(cx, |view, _, _| {
                        let txt = view.editor.text();
                        assert!(txt.contains("**bold**"), "Bold missing: {txt}");
                        assert!(txt.contains("*italic*"), "Italic missing: {txt}");
                        assert!(txt.contains("`code`"), "Inline code missing: {txt}");
                        assert!(txt.contains("## S"), "H2 missing: {txt}");
                        assert!(txt.contains("- [ ] T"), "Checklist missing: {txt}");
                        assert!(txt.contains("- Item"), "Bullet missing: {txt}");
                        assert!(txt.contains("```"), "Code block missing: {txt}");
                        view.active_note.as_ref().unwrap().path.clone()
                    })
                    .unwrap();
                let disk_md = std::fs::read_to_string(&active_path).unwrap();
                assert!(disk_md.contains("**bold**"));
                assert!(disk_md.contains("- [ ] T"));

                // Also click formatting chip fmt-bold directly in editor format bar
                draw(cx);
                click_at(cx, any_win, 462.0, menu_h + 42.0 + 15.0);
                let _ = handle.update(cx, |view, _, _| {
                    assert!(view.editor.text().matches("**bold**").count() >= 2);
                });

                // 4. Duplicate Note
                let _ = handle.update(cx, |view, win, cx| {
                    view.dispatch_cmd(NotesCmd::DuplicateNote, win, cx);
                    assert_eq!(view.notes.len(), 4);
                });

                // 5. Pin & Unpin + verify .renku-notes-meta.json persistence
                let _ = handle.update(cx, |view, win, cx| {
                    view.dispatch_cmd(NotesCmd::TogglePin, win, cx);
                    assert!(view.active_note.as_ref().unwrap().pinned);
                    view.drain_io_queue();
                });
                let meta_json =
                    std::fs::read_to_string(tmp_check.join(".renku-notes-meta.json")).unwrap();
                assert!(meta_json.contains("\"pinned\""));
                let _ = handle.update(cx, |view, win, cx| {
                    view.dispatch_cmd(NotesCmd::TogglePin, win, cx);
                    assert!(!view.active_note.as_ref().unwrap().pinned);
                    view.drain_io_queue();
                });

                // 6. Move to Trash via Alt+Backspace
                dispatch(cx, cmd_key("backspace", false));
                let trashed_path = handle
                    .update(cx, |view, _, cx| {
                        let trashed: Vec<_> =
                            view.notes.iter().filter(|n| n.in_trash).cloned().collect();
                        assert_eq!(trashed.len(), 1);
                        assert!(trashed[0].path.exists());
                        view.filter = FolderFilter::Trash;
                        view.open_note_meta(trashed[0].clone(), cx);
                        trashed[0].path.clone()
                    })
                    .unwrap();

                // 7. Trash banner Restore button restores note out of .Trash
                draw(cx);
                // In 1140px window, Restore is just left of Empty Trash in trash banner
                click_at(cx, any_win, 1005.0, menu_h + 42.0 + 18.0);
                let _ = handle.update(cx, |view, _, _| {
                    assert!(
                        !view.notes.iter().any(|n| n.in_trash),
                        "Trash banner Restore button should restore note"
                    );
                    assert!(!trashed_path.exists());
                });

                // 8. Move to Trash again -> test Empty Trash confirmation (Cancel preserves, Confirm empties)
                dispatch(cx, cmd_key("backspace", false));
                let trashed_again = handle
                    .update(cx, |view, _, cx| {
                        let t = view.notes.iter().find(|n| n.in_trash).cloned().unwrap();
                        view.filter = FolderFilter::Trash;
                        view.open_note_meta(t.clone(), cx);
                        t.path
                    })
                    .unwrap();
                assert!(trashed_again.exists());

                // Open confirmation modal via NotesCmd::EmptyTrash
                let _ = handle.update(cx, |view, win, cx| {
                    view.dispatch_cmd(NotesCmd::EmptyTrash, win, cx);
                    assert!(view.confirm_empty_trash);
                });
                assert!(trashed_again.exists(), "EmptyTrash must NOT delete before confirm");

                // Escape cancels confirmation and preserves trashed note
                draw(cx);
                dispatch(cx, key_down("escape"));
                let _ = handle.update(cx, |view, _, _| {
                    assert!(!view.confirm_empty_trash);
                    assert!(view.notes.iter().any(|n| n.in_trash));
                });
                assert!(trashed_again.exists(), "Cancel/Esc must preserve trashed notes");

                // Click Empty Trash button in Trash banner -> opens confirmation -> Enter safely cancels!
                draw(cx);
                click_at(cx, any_win, 1085.0, menu_h + 42.0 + 18.0);
                let _ = handle.update(cx, |view, _, _| {
                    assert!(
                        view.confirm_empty_trash,
                        "Trash banner Empty Trash button must open confirmation modal"
                    );
                    let spec = view.empty_trash_dialog_spec();
                    assert_eq!(spec.actions.len(), 2);
                    assert_eq!(spec.actions[0].label, "Cancel");
                    assert_eq!(spec.actions[0].style, renku_kit::ButtonStyle::Default);
                    assert_eq!(spec.actions[1].label, "Empty Trash");
                    assert_eq!(spec.actions[1].style, renku_kit::ButtonStyle::Standard);
                });
                assert!(trashed_again.exists());
                dispatch(cx, key_down("enter"));
                let _ = handle.update(cx, |view, _, _| {
                    assert!(
                        !view.confirm_empty_trash,
                        "Enter must safely dismiss Empty Trash confirmation"
                    );
                    assert!(
                        view.notes.iter().any(|n| n.in_trash),
                        "Enter must NEVER permanently wipe Trash"
                    );
                });
                assert!(
                    trashed_again.exists(),
                    "Accidental Enter must preserve trashed notes on disk"
                );

                // Re-open confirmation and explicitly confirm emptying Trash
                draw(cx);
                click_at(cx, any_win, 1085.0, menu_h + 42.0 + 18.0);
                let _ = handle.update(cx, |view, _, cx| {
                    assert!(view.confirm_empty_trash);
                    view.confirm_empty_trash_action(cx);
                    assert!(!view.confirm_empty_trash);
                    assert!(!view.notes.iter().any(|n| n.in_trash));
                });
                assert!(
                    !trashed_again.exists(),
                    "Explicit Empty Trash confirmation must permanently empty .Trash on disk"
                );

                passed_win.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        let _ = std::fs::remove_dir_all(&tmp);
        assert!(passed.get());
    }

    #[test]
    fn headless_new_folder_modal_sidebar_filters_and_view_modes() {
        let tmp = make_test_dir("folders_views");
        std::fs::create_dir_all(tmp.join("Work")).unwrap();
        std::fs::create_dir_all(tmp.join(".Trash")).unwrap();
        std::fs::write(tmp.join("Alpha.md"), "# Alpha\nTagged #alpha\n").unwrap();
        std::fs::write(tmp.join("Work/Beta.md"), "# Beta\nIn Work #work\n").unwrap();
        std::fs::write(tmp.join(".Trash/Old.md"), "# Old\nTrashed\n").unwrap();
        std::fs::write(
            tmp.join(".renku-notes-meta.json"),
            r#"{"pinned":["Alpha.md"],"trash_origin":{"Old.md":"Old.md"}}"#,
        )
        .unwrap();

        let platform = RenkuPlatform::new_headless_software(2);
        let vault = tmp.clone();
        let tmp_check = tmp.clone();
        let passed = std::rc::Rc::new(std::cell::Cell::new(false));
        let passed_app = passed.clone();

        Application::with_platform(platform).run(move |cx| {
            let bounds = Bounds::centered(None, size(px(1140.0), px(720.0)), cx);
            let passed_win = passed_app.clone();
            let open_task = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    ..Default::default()
                },
                move |window, cx| {
                    let theme = HaikuTheme::light();
                    let catalog = Catalog::load_for_locale(Some("en"));
                    let cfg = NotesLaunchConfig {
                        vault_dir: vault,
                        initial_file: None,
                        initial_view: ViewMode::Split,
                        e2e_actions_path: None,
                        headless: true,
                    };
                    cx.new(|cx| NotesView::new(theme, catalog, cfg, window, cx))
                },
            );

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let any_win: gpui::AnyWindowHandle = handle.into();
                let draw = |cx: &mut gpui::AsyncApp| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        let _ = window.draw(cx);
                    });
                };
                let dispatch = |cx: &mut gpui::AsyncApp, ev: PlatformInput| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        window.dispatch_event(ev, cx);
                    });
                };

                let menu_h = renku_menu_bar_height(&HaikuTheme::light());
                draw(cx);

                // 1. Alt+Shift+N opens New Folder modal: empty submit shows error
                dispatch(cx, cmd_key("n", true));
                dispatch(cx, key_down("enter"));
                let _ = handle.update(cx, |view, _, _| {
                    let dlg = view.new_folder_dialog.as_ref().unwrap();
                    assert!(dlg.error.is_some(), "empty folder name must show error");
                });

                // Invalid name ".." shows error
                dispatch(cx, key_char("."));
                dispatch(cx, key_char("."));
                dispatch(cx, key_down("enter"));
                let _ = handle.update(cx, |view, _, _| {
                    let dlg = view.new_folder_dialog.as_ref().unwrap();
                    assert!(dlg.error.is_some(), "'..' folder name must show error");
                });

                // Alt+A + Alt+V sanitized paste into NewFolderDialog
                let _ = handle.update(cx, |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        "Pasted\x1b[31m\u{202E}Dir".to_string(),
                    ));
                });
                dispatch(cx, cmd_key("a", false));
                dispatch(cx, cmd_key("v", false));
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(
                        view.new_folder_dialog.as_ref().unwrap().name,
                        "PastedDir"
                    );
                });

                // Escape cancels modal without creating folder
                dispatch(cx, key_down("escape"));
                let _ = handle.update(cx, |view, _, _| {
                    assert!(view.new_folder_dialog.is_none());
                });
                assert!(!tmp_check.join("PastedDir").exists());

                // 2. Click btn-sidebar-new-folder in sidebar (row 4 right side), create "Ideas"
                draw(cx);
                let row4_y = menu_h + 42.0 + 6.0 + 4.0 * 30.0 + 14.0;
                click_at(cx, any_win, 148.0, row4_y);
                let _ = handle.update(cx, |view, _, _| {
                    assert!(
                        view.new_folder_dialog.is_some(),
                        "btn-sidebar-new-folder click should open modal"
                    );
                });
                for ch in ["I", "d", "e", "a", "s"] {
                    dispatch(cx, key_char(ch));
                }
                dispatch(cx, key_down("enter"));
                let _ = handle.update(cx, |view, _, _| {
                    assert!(view.new_folder_dialog.is_none());
                    assert_eq!(view.filter, FolderFilter::Folder("Ideas".to_string()));
                    assert!(view.folders.iter().any(|f| f == "Ideas"));
                });
                assert!(tmp_check.join("Ideas").is_dir());

                // 3. Sidebar filter switching: All / Pinned / Trash / Folder / #Tag
                draw(cx);
                let row1_y = menu_h + 42.0 + 6.0 + 1.0 * 30.0 + 14.0; // All Notes
                let row2_y = menu_h + 42.0 + 6.0 + 2.0 * 30.0 + 14.0; // Pinned
                let row3_y = menu_h + 42.0 + 6.0 + 3.0 * 30.0 + 14.0; // Trash
                click_at(cx, any_win, 60.0, row1_y);
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(view.filter, FolderFilter::AllNotes);
                    assert_eq!(view.filtered_notes().len(), 2);
                });
                click_at(cx, any_win, 60.0, row2_y);
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(view.filter, FolderFilter::Pinned);
                    assert_eq!(view.filtered_notes().len(), 1);
                    assert_eq!(view.filtered_notes()[0].title, "Alpha");
                });
                click_at(cx, any_win, 60.0, row3_y);
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(view.filter, FolderFilter::Trash);
                    assert_eq!(view.filtered_notes().len(), 1);
                    assert_eq!(view.filtered_notes()[0].title, "Old");
                });
                // Folder and #Tag filters
                let _ = handle.update(cx, |view, _, _| {
                    view.filter = FolderFilter::Folder("Work".to_string());
                    assert_eq!(view.filtered_notes().len(), 1);
                    assert_eq!(view.filtered_notes()[0].title, "Beta");
                    view.filter = FolderFilter::Tag("alpha".to_string());
                    assert_eq!(view.filtered_notes().len(), 1);
                    assert_eq!(view.filtered_notes()[0].title, "Alpha");
                });

                // 4. View modes (Edit / Split / Preview) & ToggleSidebar
                dispatch(cx, cmd_key("1", false));
                draw(cx);
                let _ = handle.update(cx, |v, _, _| assert_eq!(v.view_mode, ViewMode::Edit));
                dispatch(cx, cmd_key("2", false));
                draw(cx);
                let _ = handle.update(cx, |v, _, _| assert_eq!(v.view_mode, ViewMode::Split));
                dispatch(cx, cmd_key("3", false));
                draw(cx);
                let _ = handle.update(cx, |v, _, _| assert_eq!(v.view_mode, ViewMode::Preview));
                let _ = handle.update(cx, |v, win, cx| {
                    assert!(v.show_sidebar);
                    v.dispatch_cmd(NotesCmd::ToggleSidebar, win, cx);
                    assert!(!v.show_sidebar);
                });
                draw(cx);
                let _ = handle.update(cx, |v, win, cx| {
                    v.dispatch_cmd(NotesCmd::ToggleSidebar, win, cx);
                    assert!(v.show_sidebar);
                });

                passed_win.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        let _ = std::fs::remove_dir_all(&tmp);
        assert!(passed.get());
    }

    #[test]
    fn headless_preview_checklist_toggle_tag_pill_safe_links_and_code_copy() {
        let tmp = make_test_dir("preview_interactive");
        let note_path = tmp.join("Interactive.md");
        std::fs::write(
            &note_path,
            "\
- [ ] First task

#release

[RenkuOS](https://renkuos.org)

```rust
fn demo_code() {}
```
",
        )
        .unwrap();

        let platform = RenkuPlatform::new_headless_software(2);
        let vault = tmp.clone();
        let note_check = note_path.clone();
        let passed = std::rc::Rc::new(std::cell::Cell::new(false));
        let passed_app = passed.clone();

        Application::with_platform(platform).run(move |cx| {
            let bounds = Bounds::centered(None, size(px(1140.0), px(720.0)), cx);
            let passed_win = passed_app.clone();
            let open_task = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    ..Default::default()
                },
                move |window, cx| {
                    let theme = HaikuTheme::light();
                    let catalog = Catalog::load_for_locale(Some("en"));
                    let cfg = NotesLaunchConfig {
                        vault_dir: vault,
                        initial_file: Some(note_path),
                        initial_view: ViewMode::Preview,
                        e2e_actions_path: None,
                        headless: true,
                    };
                    cx.new(|cx| NotesView::new(theme, catalog, cfg, window, cx))
                },
            );

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let any_win: gpui::AnyWindowHandle = handle.into();
                let draw = |cx: &mut gpui::AsyncApp| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        let _ = window.draw(cx);
                    });
                };

                let menu_h = renku_menu_bar_height(&HaikuTheme::light());
                let preview_x = 196.0 + 248.0 + 16.0;
                let preview_y = menu_h + 42.0 + 14.0;
                draw(cx);

                // 1. Click checklist item chk-0-0 in Preview -> mutates .md and saves
                click_at(cx, any_win, preview_x + 24.0, preview_y + 12.0);
                let _ = handle.update(cx, |view, _, _| {
                    assert!(
                        view.editor.text().contains("- [x] First task"),
                        "Checklist click in Preview must toggle checkbox! got: {}",
                        view.editor.text()
                    );
                    assert!(view.flush_active_save_sync().is_ok());
                });
                assert!(
                    std::fs::read_to_string(&note_check)
                        .unwrap()
                        .contains("- [x] First task")
                );

                // 2. Click inline #release tag pill in Preview -> sets FolderFilter::Tag("release")
                draw(cx);
                click_at(cx, any_win, preview_x + 24.0, preview_y + 44.0);
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(
                        view.filter,
                        FolderFilter::Tag("release".to_string()),
                        "Clicking inline #release tag pill should filter by tag"
                    );
                });

                // 3. Click safe link [RenkuOS](https://renkuos.org) in Preview + test unsafe link guard
                draw(cx);
                for dy in [76.0, 82.0, 88.0] {
                    click_at(cx, any_win, preview_x + 24.0, preview_y + dy);
                }
                let _ = handle.update(cx, |view, _, cx| {
                    assert_eq!(
                        view.last_opened_link.as_deref(),
                        Some("https://renkuos.org"),
                        "Clicking safe link should invoke open_markdown_link"
                    );
                    assert!(
                        !view.open_markdown_link("javascript:alert(1)", cx),
                        "javascript: URL must be blocked"
                    );
                    assert!(
                        !view.open_markdown_link("file:///etc/passwd", cx),
                        "file: URL must be blocked"
                    );
                    assert!(
                        !view.open_markdown_link("https://evil.com/$(whoami)", cx),
                        "shell-unsafe URL must be blocked"
                    );
                    assert_eq!(
                        view.last_opened_link.as_deref(),
                        Some("https://renkuos.org"),
                        "blocked links must not overwrite last_opened_link"
                    );
                    assert!(
                        view.status_toast
                            .as_ref()
                            .is_some_and(|(m, _)| m.contains("Blocked unsafe link"))
                    );
                });

                // 4. Click Code Block Copy button in Preview (right side of code block header)
                draw(cx);
                // Preview right edge = 1140 - scrollbar(~14) - pad(16) - block_px(4) - hdr_px(10) - half_btn(~22)
                for dy in [112.0, 120.0, 128.0] {
                    click_at(cx, any_win, 1072.0, preview_y + dy);
                }
                let _ = handle.update(cx, |view, _, cx| {
                    let clip = cx.read_from_clipboard().and_then(|c| c.text());
                    assert_eq!(
                        clip.as_deref(),
                        Some("fn demo_code() {}"),
                        "Code Block Copy button should copy code block to clipboard"
                    );
                    assert!(
                        view.status_toast
                            .as_ref()
                            .is_some_and(|(m, _)| m.contains("Copied code block"))
                    );
                });

                passed_win.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        let _ = std::fs::remove_dir_all(&tmp);
        assert!(passed.get());
    }

    #[test]
    fn headless_search_box_chords_altgr_menubar_and_context_menus() {
        // Verify Haiku AltGr modifier rule directly: Alt-only is NOT cmd_mod on Haiku!
        let alt_only = Modifiers {
            alt: true,
            ..Default::default()
        };
        let platform_only = Modifiers {
            platform: true,
            ..Default::default()
        };
        let ctrl_only = Modifiers {
            control: true,
            ..Default::default()
        };
        assert!(!is_cmd_modifier_for_os(alt_only, true));
        assert!(is_cmd_modifier_for_os(platform_only, true));
        assert!(is_cmd_modifier_for_os(ctrl_only, true));
        assert!(is_cmd_modifier_for_os(alt_only, false));

        let tmp = make_test_dir("search_ctx");
        std::fs::write(tmp.join("Alpha.md"), "# Alpha\nFirst note body\n").unwrap();
        std::fs::write(tmp.join("Beta.md"), "# Beta\nSecond note body\n").unwrap();

        let platform = RenkuPlatform::new_headless_software(2);
        let vault = tmp.clone();
        let passed = std::rc::Rc::new(std::cell::Cell::new(false));
        let passed_app = passed.clone();

        Application::with_platform(platform).run(move |cx| {
            let bounds = Bounds::centered(None, size(px(1140.0), px(720.0)), cx);
            let passed_win = passed_app.clone();
            let open_task = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    ..Default::default()
                },
                move |window, cx| {
                    let theme = HaikuTheme::light();
                    let catalog = Catalog::load_for_locale(Some("en"));
                    let cfg = NotesLaunchConfig {
                        vault_dir: vault,
                        initial_file: None,
                        initial_view: ViewMode::Split,
                        e2e_actions_path: None,
                        headless: true,
                    };
                    cx.new(|cx| NotesView::new(theme, catalog, cfg, window, cx))
                },
            );

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let any_win: gpui::AnyWindowHandle = handle.into();
                let draw = |cx: &mut gpui::AsyncApp| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        let _ = window.draw(cx);
                    });
                };
                let dispatch = |cx: &mut gpui::AsyncApp, ev: PlatformInput| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        window.dispatch_event(ev, cx);
                    });
                };

                let menu_h = renku_menu_bar_height(&HaikuTheme::light());
                draw(cx);

                // 1. Menu bar open -> typing in editor closes menu bar
                let _ = handle.update(cx, |v, _, _| {
                    v.menu_bar.toggle(0);
                    assert!(v.menu_bar.open_menu.is_some());
                });
                dispatch(cx, key_char("Z"));
                let _ = handle.update(cx, |v, _, _| {
                    assert!(
                        v.menu_bar.open_menu.is_none(),
                        "Typing in editor must close open menu bar"
                    );
                });

                // 2. Search box: Alt+F focuses, typing filters, global shortcuts guarded
                dispatch(cx, cmd_key("f", false));
                let _ = handle.update(cx, |v, _, _| assert!(v.search_focused));
                for ch in ["B", "e", "t", "a"] {
                    dispatch(cx, key_char(ch));
                }
                // Global shortcut Alt+N while search is focused must NOT create a note!
                dispatch(cx, cmd_key("n", false));
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(v.search_query, "Beta");
                    assert_eq!(v.notes.len(), 2, "Alt+N must be guarded while search is focused");
                    assert_eq!(v.filtered_notes().len(), 1);
                });

                // Search Alt+C / Alt+X / Alt+V / Alt+A chords
                dispatch(cx, cmd_key("c", false));
                let _ = handle.update(cx, |_, _, cx| {
                    assert_eq!(
                        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
                        Some("Beta")
                    );
                });
                dispatch(cx, cmd_key("x", false));
                let _ = handle.update(cx, |v, _, cx| {
                    assert_eq!(v.search_query, "");
                    assert_eq!(
                        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
                        Some("Beta")
                    );
                });
                dispatch(cx, cmd_key("v", false));
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(v.search_query, "Beta");
                });
                dispatch(cx, cmd_key("a", false));
                dispatch(cx, key_char("A"));
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(v.search_query, "A", "Alt+A + type must replace search query");
                });

                // Click clear-search (×) button inside search box
                draw(cx);
                for dx in [322.0, 330.0, 338.0, 346.0] {
                    click_at(cx, any_win, dx, menu_h + 21.0);
                }
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(v.search_query, "", "× button must clear search query");
                    v.search_focused = false;
                });

                // 3. Context menus: Editor, Preview, NoteCard + Copy/CopyNote/CopyAsHtml/Undo/Redo
                draw(cx);
                // Right-click Editor pane
                dispatch(cx, mouse_down(MouseButton::Right, 550.0, menu_h + 42.0 + 60.0));
                let _ = handle.update(cx, |v, win, cx| {
                    assert_eq!(
                        v.context_menu.map(|c| c.target),
                        Some(ContextMenuTarget::Editor)
                    );
                    let before_undo = v.editor.text();
                    v.dispatch_cmd(NotesCmd::Undo, win, cx);
                    assert_ne!(v.editor.text(), before_undo);
                    v.dispatch_cmd(NotesCmd::Redo, win, cx);
                    assert_eq!(v.editor.text(), before_undo);
                });

                // Right-click Preview pane
                draw(cx);
                dispatch(cx, mouse_down(MouseButton::Right, 920.0, menu_h + 42.0 + 60.0));
                let _ = handle.update(cx, |v, win, cx| {
                    assert_eq!(
                        v.context_menu.map(|c| c.target),
                        Some(ContextMenuTarget::Preview)
                    );
                    v.dispatch_cmd(NotesCmd::Copy, win, cx);
                    assert!(cx.read_from_clipboard().and_then(|c| c.text()).is_some());
                    v.dispatch_cmd(NotesCmd::CopyNote, win, cx);
                    assert_eq!(
                        cx.read_from_clipboard().and_then(|c| c.text()),
                        Some(v.editor.text())
                    );
                    v.dispatch_cmd(NotesCmd::CopyAsHtml, win, cx);
                    let html = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
                    assert!(html.contains("<!doctype html>"));
                });

                // Right-click NoteCard in note list
                draw(cx);
                dispatch(cx, mouse_down(MouseButton::Right, 260.0, menu_h + 42.0 + 40.0));
                let _ = handle.update(cx, |v, _, _| {
                    assert_eq!(
                        v.context_menu.map(|c| c.target),
                        Some(ContextMenuTarget::NoteCard)
                    );
                });
                dispatch(cx, key_down("escape"));
                let _ = handle.update(cx, |v, _, _| {
                    assert!(v.context_menu.is_none());
                });

                passed_win.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        let _ = std::fs::remove_dir_all(&tmp);
        assert!(passed.get());
    }

    #[test]
    fn headless_e2e_actions_runner_drives_full_gui_workflow() {
        let tmp = make_test_dir("e2e_runner");
        let actions_path = tmp.join("flow.actions");
        let marker_path = tmp.join("state.marker");
        let script = format!(
            "\
cmd new-folder
type SprintFolder
key enter
cmd new-note
key enter
cmd format-checklist
type Ship E2E
cmd save
cmd view-preview
cmd toggle-checklist 1
cmd pin
cmd trash
cmd filter-trash
cmd empty-trash
cmd cancel-empty-trash
cmd restore
marker {}
quit
",
            marker_path.display()
        );
        std::fs::write(&actions_path, script).unwrap();

        let platform = RenkuPlatform::new_headless_software(20);
        let vault = tmp.clone();
        let actions = actions_path.clone();

        Application::with_platform(platform).run(move |cx| {
            let bounds = Bounds::centered(None, size(px(1140.0), px(720.0)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    ..Default::default()
                },
                move |window, cx| {
                    let theme = HaikuTheme::light();
                    let catalog = Catalog::load_for_locale(Some("en"));
                    let cfg = NotesLaunchConfig {
                        vault_dir: vault,
                        initial_file: None,
                        initial_view: ViewMode::Split,
                        e2e_actions_path: Some(actions),
                        headless: true,
                    };
                    cx.new(|cx| NotesView::new(theme, catalog, cfg, window, cx))
                },
            )
            .detach();
        });

        assert!(tmp.join("SprintFolder").is_dir(), "SprintFolder must be created");
        let marker = std::fs::read_to_string(&marker_path).expect("marker file must be written");
        assert!(marker.contains("folders=SprintFolder"), "marker={marker}");
        assert!(marker.contains("trash=0"), "marker={marker}");
        assert!(marker.contains("modal=none"), "marker={marker}");

        let md_files: Vec<_> = std::fs::read_dir(tmp.join("SprintFolder"))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("md"))
            .collect();
        assert_eq!(md_files.len(), 1, "restored note must be in SprintFolder");
        let saved_md = std::fs::read_to_string(&md_files[0]).unwrap();
        assert!(
            saved_md.contains("- [x] Ship E2E"),
            "toggled checklist must persist on disk, got: {saved_md}"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn headless_blinking_caret_idle_disarm_localized_welcome_and_tooltips() {
        // Verify Haiku 500ms caret blink cadence and zero-jargon localized welcome notes
        let blink_check = CaretBlinkState::new();
        assert!(blink_check.is_visible_at(0));
        assert!(blink_check.is_visible_at(499));
        assert!(!blink_check.is_visible_at(500));
        assert!(blink_check.is_visible_at(1000));

        for lang in ["en", "fr", "de", "es", "ja"] {
            let cat = Catalog::load_for_locale(Some(lang));
            let welcome = build_welcome_note(&cat);
            assert!(
                !welcome.contains("BFS"),
                "Welcome note for {lang} must not expose BFS jargon"
            );
            assert!(
                welcome.starts_with(&format!("# {}\n", cat.tr("WelcomeTitle"))),
                "Welcome note title must be localized for {lang}"
            );
        }

        let tmp = make_test_dir("caret_i18n_fr");
        let platform = RenkuPlatform::new_headless_software(2);
        let vault = tmp.clone();
        let passed = std::rc::Rc::new(std::cell::Cell::new(false));
        let passed_app = passed.clone();

        Application::with_platform(platform).run(move |cx| {
            let bounds = Bounds::centered(None, size(px(1140.0), px(720.0)), cx);
            let passed_win = passed_app.clone();
            let open_task = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    ..Default::default()
                },
                move |window, cx| {
                    let theme = HaikuTheme::light();
                    let catalog = Catalog::load_for_locale(Some("fr"));
                    let cfg = NotesLaunchConfig {
                        vault_dir: vault,
                        initial_file: None,
                        initial_view: ViewMode::Split,
                        e2e_actions_path: None,
                        headless: true,
                    };
                    cx.new(|cx| NotesView::new(theme, catalog, cfg, window, cx))
                },
            );

            cx.spawn(async move |cx| {
                let handle = open_task.await.unwrap();
                let any_win: gpui::AnyWindowHandle = handle.into();
                let draw = |cx: &mut gpui::AsyncApp| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        let _ = window.draw(cx);
                    });
                };
                let dispatch = |cx: &mut gpui::AsyncApp, ev: PlatformInput| {
                    let _ = cx.update_window(any_win, |_, window, cx| {
                        window.dispatch_event(ev, cx);
                    });
                };

                // 1. Fresh vault welcome note is localized in French with no BFS jargon
                draw(cx);
                let _ = handle.update(cx, |view, _, _| {
                    let text = view.editor.text();
                    assert!(text.contains("Bienvenue dans Notes"));
                    assert!(text.contains("indexée automatiquement pour la recherche"));
                    assert!(!text.contains("BFS"));

                    // Formatting chip tooltips are localized in French
                    assert_eq!(view.fmt_chip_tooltip(&NotesCmd::FormatBold), "Gras (Alt+B)");
                    assert_eq!(
                        view.fmt_chip_tooltip(&NotesCmd::FormatItalic),
                        "Italique (Alt+I)"
                    );
                    assert_eq!(
                        view.fmt_chip_tooltip(&NotesCmd::FormatCode),
                        "Code en ligne (Alt+K)"
                    );
                    assert_eq!(
                        view.fmt_chip_tooltip(&NotesCmd::FormatHeading),
                        "Titre (Alt+H)"
                    );
                    assert_eq!(
                        view.fmt_chip_tooltip(&NotesCmd::FormatChecklist),
                        "Liste de tâches (Alt+L)"
                    );
                    assert_eq!(
                        view.fmt_chip_tooltip(&NotesCmd::FormatBullet),
                        "Liste à puces"
                    );
                    assert_eq!(
                        view.fmt_chip_tooltip(&NotesCmd::FormatCodeBlock),
                        "Bloc de code"
                    );

                    // Editor caret is active and blink timer is armed
                    assert_eq!(view.active_caret_target(), Some(CaretTarget::Editor));
                    assert!(view.caret_blink.is_timer_armed());
                });

                // 2. New Note uses localized "Nouvelle note" title and accurate cursor column
                let _ = handle.update(cx, |view, win, cx| {
                    view.dispatch_cmd(NotesCmd::NewNote, win, cx);
                    assert_eq!(
                        view.active_note.as_ref().map(|n| n.title.as_str()),
                        Some("Nouvelle note")
                    );
                    assert_eq!(view.editor.text(), "# Nouvelle note\n\n");
                    assert_eq!(view.editor.cursor_line, 0);
                    assert_eq!(view.editor.cursor_col, 2 + "Nouvelle note".chars().count());
                });

                // 3. Editor selection disarms caret timer to 0 Hz idle
                dispatch(cx, cmd_key("a", false));
                draw(cx);
                let _ = handle.update(cx, |view, _, _| {
                    assert!(view.editor.has_selection());
                    assert_eq!(view.active_caret_target(), None);
                    assert!(
                        !view.caret_blink.is_timer_armed(),
                        "Caret blink timer must disarm when editor has selection"
                    );
                });

                // 4. Preview mode disarms caret timer to 0 Hz idle
                dispatch(cx, cmd_key("3", false));
                draw(cx);
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(view.view_mode, ViewMode::Preview);
                    assert_eq!(view.active_caret_target(), None);
                    assert!(
                        !view.caret_blink.is_timer_armed(),
                        "Caret blink timer must disarm in Preview mode (0 Hz idle)"
                    );
                });

                // 5. Search box arms caret while focused, disarms on SelectAll and on blur (Esc)
                dispatch(cx, cmd_key("f", false));
                draw(cx);
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(view.active_caret_target(), Some(CaretTarget::Search));
                    assert!(view.caret_blink.is_timer_armed());
                });
                dispatch(cx, key_char("a"));
                draw(cx);
                dispatch(cx, cmd_key("a", false));
                draw(cx);
                let _ = handle.update(cx, |view, _, _| {
                    assert!(view.search_selected_all);
                    assert_eq!(view.active_caret_target(), None);
                    assert!(!view.caret_blink.is_timer_armed());
                });
                dispatch(cx, key_down("escape")); // clears query
                dispatch(cx, key_down("escape")); // unfocuses search
                draw(cx);
                let _ = handle.update(cx, |view, _, _| {
                    assert!(!view.search_focused);
                    assert_eq!(view.active_caret_target(), None);
                    assert!(
                        !view.caret_blink.is_timer_armed(),
                        "Unfocused search in Preview mode must disarm to 0 Hz idle"
                    );
                });

                // 6. New Folder modal arms caret (renders empty with caret before placeholder, never "Folder name…|")
                dispatch(cx, cmd_key("n", true));
                draw(cx);
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(view.active_caret_target(), Some(CaretTarget::NewFolder));
                    assert!(view.caret_blink.is_timer_armed());
                });
                dispatch(cx, key_char("P"));
                draw(cx);
                dispatch(cx, key_down("escape"));
                draw(cx);
                let _ = handle.update(cx, |view, _, _| {
                    assert!(view.new_folder_dialog.is_none());
                    assert_eq!(view.active_caret_target(), None);
                    assert!(!view.caret_blink.is_timer_armed());
                });

                // 7. Empty Trash modal disarms caret and makes Cancel the safe default (localized in French)
                dispatch(cx, cmd_key("2", false)); // back to Split
                dispatch(cx, key_down("escape")); // clear earlier editor selection so caret arms
                draw(cx);
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(view.active_caret_target(), Some(CaretTarget::Editor));
                    assert!(view.caret_blink.is_timer_armed());
                    view.confirm_empty_trash = true;
                });
                draw(cx);
                let _ = handle.update(cx, |view, _, _| {
                    assert_eq!(view.active_caret_target(), None);
                    assert!(
                        !view.caret_blink.is_timer_armed(),
                        "Empty Trash modal must disarm caret to 0 Hz idle"
                    );
                    let spec = view.empty_trash_dialog_spec();
                    assert_eq!(spec.actions[0].label, "Annuler");
                    assert_eq!(spec.actions[0].style, renku_kit::ButtonStyle::Default);
                    assert_eq!(spec.actions[1].label, "Vider la corbeille");
                    assert_eq!(spec.actions[1].style, renku_kit::ButtonStyle::Standard);
                });
                dispatch(cx, key_down("return"));
                let _ = handle.update(cx, |view, _, _| {
                    assert!(!view.confirm_empty_trash);
                });

                passed_win.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });

        let _ = std::fs::remove_dir_all(&tmp);
        assert!(passed.get());
    }
}
