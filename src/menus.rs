// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use crate::i18n::Catalog;
use crate::model::ViewMode;
use crate::recent::RecentNotes;
use renku_kit::{MenuItem, TopMenu};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotesCmd {
    NewNote,
    NewFolder,
    OpenFile,
    OpenRecent(usize),
    ClearRecent,
    SaveNow,
    ExportHtml,
    ExportMarkdown,
    PageSetup,
    Print,
    MoveToTrash,
    RestoreFromTrash,
    EmptyTrash,
    Quit,
    Undo,
    Redo,
    Cut,
    Copy,
    CopyNote,
    CopyAsHtml,
    Paste,
    SelectAll,
    DuplicateNote,
    FocusSearch,
    TogglePin,
    FormatBold,
    FormatItalic,
    FormatCode,
    FormatHeading,
    FormatChecklist,
    FormatBullet,
    FormatCodeBlock,
    SetViewMode(ViewMode),
    ToggleSidebar,
}

pub struct NotesMenuSpec {
    pub menus: Vec<TopMenu>,
    pub item_cmds: Vec<Vec<Option<NotesCmd>>>,
    pub sub_cmds: Vec<Vec<Vec<Option<NotesCmd>>>>,
}

pub struct NotesMenuState {
    pub has_note: bool,
    pub note_in_trash: bool,
    pub note_pinned: bool,
    pub note_external: bool,
    pub trash_non_empty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub has_selection: bool,
    pub view_mode: ViewMode,
    pub show_sidebar: bool,
    pub printing: bool,
}

pub fn build_notes_menus(
    catalog: &Catalog,
    recent: &RecentNotes,
    st: &NotesMenuState,
) -> NotesMenuSpec {
    let mut recent_items = Vec::new();
    let mut recent_cmds = Vec::new();
    if recent.is_empty() {
        recent_items.push(MenuItem::disabled(catalog.tr("No Recent Notes")));
        recent_cmds.push(None);
    } else {
        for (i, label) in recent.display_labels().into_iter().enumerate() {
            recent_items.push(MenuItem::action(label));
            recent_cmds.push(Some(NotesCmd::OpenRecent(i)));
        }
        recent_items.push(MenuItem::Separator);
        recent_cmds.push(None);
        recent_items.push(MenuItem::action(catalog.tr("Clear Recent")));
        recent_cmds.push(Some(NotesCmd::ClearRecent));
    }

    let file_entries: Vec<(MenuItem, Option<NotesCmd>, Vec<Option<NotesCmd>>)> = vec![
        (
            MenuItem::action(catalog.tr("New Note")).with_shortcut("Alt+N"),
            Some(NotesCmd::NewNote),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("New Folder…")).with_shortcut("Alt+Shift+N"),
            Some(NotesCmd::NewFolder),
            Vec::new(),
        ),
        (MenuItem::Separator, None, Vec::new()),
        (
            MenuItem::action(catalog.tr("Open…")).with_shortcut("Alt+O"),
            Some(NotesCmd::OpenFile),
            Vec::new(),
        ),
        (
            MenuItem::submenu(catalog.tr("Open Recent"), recent_items),
            None,
            recent_cmds,
        ),
        (
            MenuItem::action(catalog.tr("Save"))
                .with_shortcut("Alt+S")
                .with_enabled(st.has_note && !st.note_in_trash),
            Some(NotesCmd::SaveNow),
            Vec::new(),
        ),
        (MenuItem::Separator, None, Vec::new()),
        (
            MenuItem::action(catalog.tr("Export as HTML…")).with_enabled(st.has_note),
            Some(NotesCmd::ExportHtml),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Export as Markdown…")).with_enabled(st.has_note),
            Some(NotesCmd::ExportMarkdown),
            Vec::new(),
        ),
        (MenuItem::Separator, None, Vec::new()),
        (
            MenuItem::action(catalog.tr("Page Setup…")).with_enabled(!st.printing),
            Some(NotesCmd::PageSetup),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Print…"))
                .with_shortcut("Alt+P")
                .with_enabled(st.has_note && !st.printing),
            Some(NotesCmd::Print),
            Vec::new(),
        ),
        (MenuItem::Separator, None, Vec::new()),
        (
            if st.note_in_trash {
                MenuItem::action(catalog.tr("Restore Note")).with_enabled(st.has_note)
            } else {
                MenuItem::action(catalog.tr("Move to Trash"))
                    .with_shortcut("Alt+Backspace")
                    .with_enabled(st.has_note && !st.note_external)
            },
            Some(if st.note_in_trash {
                NotesCmd::RestoreFromTrash
            } else {
                NotesCmd::MoveToTrash
            }),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Empty Trash")).with_enabled(st.trash_non_empty),
            Some(NotesCmd::EmptyTrash),
            Vec::new(),
        ),
        (MenuItem::Separator, None, Vec::new()),
        (
            MenuItem::action(catalog.tr("Quit")).with_shortcut("Alt+Q"),
            Some(NotesCmd::Quit),
            Vec::new(),
        ),
    ];

    let editable = st.has_note && !st.note_in_trash;
    let edit_entries: Vec<(MenuItem, Option<NotesCmd>, Vec<Option<NotesCmd>>)> = vec![
        (
            MenuItem::action(catalog.tr("Undo"))
                .with_shortcut("Alt+Z")
                .with_enabled(editable && st.can_undo),
            Some(NotesCmd::Undo),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Redo"))
                .with_shortcut("Alt+Y")
                .with_enabled(editable && st.can_redo),
            Some(NotesCmd::Redo),
            Vec::new(),
        ),
        (MenuItem::Separator, None, Vec::new()),
        (
            MenuItem::action(catalog.tr("Cut"))
                .with_shortcut("Alt+X")
                .with_enabled(editable && st.has_selection),
            Some(NotesCmd::Cut),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Copy"))
                .with_shortcut("Alt+C")
                .with_enabled(st.has_note),
            Some(NotesCmd::Copy),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Paste"))
                .with_shortcut("Alt+V")
                .with_enabled(editable),
            Some(NotesCmd::Paste),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Select All"))
                .with_shortcut("Alt+A")
                .with_enabled(editable),
            Some(NotesCmd::SelectAll),
            Vec::new(),
        ),
        (MenuItem::Separator, None, Vec::new()),
        (
            MenuItem::action(catalog.tr("Duplicate Note"))
                .with_enabled(st.has_note && !st.note_in_trash && !st.note_external),
            Some(NotesCmd::DuplicateNote),
            Vec::new(),
        ),
        (MenuItem::Separator, None, Vec::new()),
        (
            MenuItem::action(catalog.tr("Search Notes…")).with_shortcut("Alt+F"),
            Some(NotesCmd::FocusSearch),
            Vec::new(),
        ),
        (
            MenuItem::action(if st.note_pinned {
                catalog.tr("Unpin Note")
            } else {
                catalog.tr("Pin Note")
            })
            .with_enabled(editable && !st.note_external),
            Some(NotesCmd::TogglePin),
            Vec::new(),
        ),
    ];

    let format_entries: Vec<(MenuItem, Option<NotesCmd>, Vec<Option<NotesCmd>>)> = vec![
        (
            MenuItem::action(catalog.tr("Bold"))
                .with_shortcut("Alt+B")
                .with_enabled(editable),
            Some(NotesCmd::FormatBold),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Italic"))
                .with_shortcut("Alt+I")
                .with_enabled(editable),
            Some(NotesCmd::FormatItalic),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Inline Code"))
                .with_shortcut("Alt+K")
                .with_enabled(editable),
            Some(NotesCmd::FormatCode),
            Vec::new(),
        ),
        (MenuItem::Separator, None, Vec::new()),
        (
            MenuItem::action(catalog.tr("Heading"))
                .with_shortcut("Alt+H")
                .with_enabled(editable),
            Some(NotesCmd::FormatHeading),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Checklist"))
                .with_shortcut("Alt+L")
                .with_enabled(editable),
            Some(NotesCmd::FormatChecklist),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Bullet List")).with_enabled(editable),
            Some(NotesCmd::FormatBullet),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Code Block")).with_enabled(editable),
            Some(NotesCmd::FormatCodeBlock),
            Vec::new(),
        ),
    ];

    let view_entries: Vec<(MenuItem, Option<NotesCmd>, Vec<Option<NotesCmd>>)> = vec![
        (
            MenuItem::action(catalog.tr("Edit Mode"))
                .with_shortcut("Alt+1")
                .with_checked(st.view_mode == ViewMode::Edit),
            Some(NotesCmd::SetViewMode(ViewMode::Edit)),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Split Mode"))
                .with_shortcut("Alt+2")
                .with_checked(st.view_mode == ViewMode::Split),
            Some(NotesCmd::SetViewMode(ViewMode::Split)),
            Vec::new(),
        ),
        (
            MenuItem::action(catalog.tr("Preview Mode"))
                .with_shortcut("Alt+3")
                .with_checked(st.view_mode == ViewMode::Preview),
            Some(NotesCmd::SetViewMode(ViewMode::Preview)),
            Vec::new(),
        ),
        (MenuItem::Separator, None, Vec::new()),
        (
            MenuItem::action(catalog.tr("Show Sidebar")).with_checked(st.show_sidebar),
            Some(NotesCmd::ToggleSidebar),
            Vec::new(),
        ),
    ];

    let all = [
        (catalog.tr("File"), file_entries),
        (catalog.tr("Edit"), edit_entries),
        (catalog.tr("Format"), format_entries),
        (catalog.tr("View"), view_entries),
    ];

    let mut menus = Vec::with_capacity(all.len());
    let mut item_cmds = Vec::with_capacity(all.len());
    let mut sub_cmds = Vec::with_capacity(all.len());
    for (title, entries) in all {
        let mut items = Vec::with_capacity(entries.len());
        let mut cmds = Vec::with_capacity(entries.len());
        let mut subs = Vec::with_capacity(entries.len());
        for (item, cmd, sub) in entries {
            items.push(item);
            cmds.push(cmd);
            subs.push(sub);
        }
        menus.push(TopMenu::new(title, items));
        item_cmds.push(cmds);
        sub_cmds.push(subs);
    }

    NotesMenuSpec {
        menus,
        item_cmds,
        sub_cmds,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn menu_spec_matches_items_and_recent_submenus() {
        let cat = Catalog::default();
        let mut recent = RecentNotes::new();
        recent.record(PathBuf::from("/boot/home/Notes/plan.md"));
        let st = NotesMenuState {
            has_note: true,
            note_in_trash: false,
            note_pinned: false,
            note_external: false,
            trash_non_empty: true,
            can_undo: true,
            can_redo: false,
            has_selection: true,
            view_mode: ViewMode::Split,
            show_sidebar: true,
            printing: false,
        };
        let spec = build_notes_menus(&cat, &recent, &st);
        assert_eq!(spec.menus.len(), 4);
        assert_eq!(spec.menus[0].items.len(), spec.item_cmds[0].len());
        assert_eq!(spec.sub_cmds[0][4][0], Some(NotesCmd::OpenRecent(0)));
        assert_eq!(spec.sub_cmds[0][4][2], Some(NotesCmd::ClearRecent));
    }
}
