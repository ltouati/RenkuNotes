// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use crate::model::is_unsafe_display_char;
use std::collections::VecDeque;

const MAX_UNDO_DEPTH: usize = 128;
const MAX_UNDO_BUDGET_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_NOTE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_NOTE_LINES: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Eq)]
struct EditorSnapshot {
    lines: Vec<String>,
    cursor_line: usize,
    cursor_col: usize,
    selection_anchor: Option<(usize, usize)>,
    est_bytes: usize,
}

impl EditorSnapshot {
    fn estimate_bytes(lines: &[String]) -> usize {
        lines
            .iter()
            .map(|l| l.len() + std::mem::size_of::<String>())
            .sum::<usize>()
            + std::mem::size_of::<Self>()
    }
}

/// A single wrapped visual row produced from one logical line of `EditorBuffer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisualRow {
    pub line_idx: usize,
    /// True only for the first visual row of a logical line (controls line-number gutter).
    pub is_first: bool,
    /// Inclusive starting character index in `lines[line_idx]`.
    pub start_char: usize,
    /// Exclusive ending character index in `lines[line_idx]`.
    pub end_char: usize,
    /// Sanitized display text (tabs expanded to 2 spaces) for this visual row.
    pub display_text: String,
    /// Map from logical char offset `(0..=(end_char - start_char))` -> byte offset in `display_text`.
    pub char_to_display_byte: Vec<usize>,
}

impl VisualRow {
    /// Convert a logical character column inside `lines[line_idx]` to a byte offset in `display_text`.
    pub fn display_byte_for_col(&self, col: usize) -> usize {
        let rel = col.saturating_sub(self.start_char);
        self.char_to_display_byte
            .get(rel)
            .copied()
            .unwrap_or(self.display_text.len())
    }

    /// Convert a byte offset in `display_text` (e.g. from `ShapedLine::closest_index_for_x`)
    /// back to the closest logical character column in `lines[line_idx]`.
    pub fn col_for_display_byte(&self, byte_idx: usize) -> usize {
        let mut best_rel = 0usize;
        let mut best_dist = usize::MAX;
        for (rel, &b) in self.char_to_display_byte.iter().enumerate() {
            let d = b.abs_diff(byte_idx);
            if d <= best_dist {
                best_dist = d;
                best_rel = rel;
            }
        }
        self.start_char + best_rel
    }
}

fn display_col_width(ch: char) -> usize {
    if ch == '\t' || (ch as u32) >= 0x1100 {
        2
    } else if is_unsafe_display_char(ch) {
        0
    } else {
        1
    }
}

/// Soft-wrap a single logical line into uniform visual rows at word boundaries with
/// zero per-char allocations, full ANSI CSI/OSC escape stripping, and 2-column tab/CJK weighting.
pub fn wrap_line_visual_rows(line_idx: usize, line: &str, max_cols: usize) -> Vec<VisualRow> {
    let max_cols = max_cols.max(16);
    if line.is_empty() {
        return vec![VisualRow {
            line_idx,
            is_first: true,
            start_char: 0,
            end_char: 0,
            display_text: String::new(),
            char_to_display_byte: vec![0],
        }];
    }

    // Build sanitized per-char metadata in one linear pass (no per-char heap allocations).
    // Each char maps to its display width (0 if stripped by ANSI/control filter) and emitted bytes.
    let mut rows = Vec::new();
    let mut row_start_char = 0usize;
    let mut cur_display = String::new();
    let mut cur_map = Vec::with_capacity(max_cols + 1);
    let mut cur_cols = 0usize;
    let mut last_break: Option<(usize, usize, usize)> = None; // (rel_char_after_ws, display_byte, cols_at_break)
    let mut char_idx = 0usize;

    #[derive(Clone, Copy)]
    enum AnsiState {
        Normal,
        Esc,
        Csi,
        Osc,
        OscEsc,
    }
    let mut ansi = AnsiState::Normal;

    for ch in line.chars() {
        let mut emit_tab = false;
        let mut emit_char: Option<char> = None;
        match ansi {
            AnsiState::Normal => {
                if ch == '\x1B' {
                    ansi = AnsiState::Esc;
                } else if ch == '\t' {
                    emit_tab = true;
                } else if !is_unsafe_display_char(ch) {
                    emit_char = Some(ch);
                }
            }
            AnsiState::Esc => match ch {
                '[' => ansi = AnsiState::Csi,
                ']' | 'P' | '_' | '^' | 'X' => ansi = AnsiState::Osc,
                _ => ansi = AnsiState::Normal,
            },
            AnsiState::Csi => {
                if ('@'..='~').contains(&ch) {
                    ansi = AnsiState::Normal;
                }
            }
            AnsiState::Osc => {
                if ch == '\x07' {
                    ansi = AnsiState::Normal;
                } else if ch == '\x1B' {
                    ansi = AnsiState::OscEsc;
                }
            }
            AnsiState::OscEsc => {
                ansi = AnsiState::Normal;
            }
        }

        let w = if emit_tab {
            2
        } else if let Some(c) = emit_char {
            display_col_width(c)
        } else {
            0
        };

        if cur_cols > 0 && cur_cols + w > max_cols {
            if let Some((brk_rel, brk_byte, _)) = last_break
                && brk_rel > 0
            {
                let tail_display = cur_display.split_off(brk_byte);
                let tail_map: Vec<usize> = cur_map
                    .split_off(brk_rel)
                    .into_iter()
                    .map(|b| b - brk_byte)
                    .collect();
                cur_map.push(cur_display.len());
                let end_c = row_start_char + brk_rel;
                rows.push(VisualRow {
                    line_idx,
                    is_first: row_start_char == 0,
                    start_char: row_start_char,
                    end_char: end_c,
                    display_text: std::mem::take(&mut cur_display),
                    char_to_display_byte: std::mem::take(&mut cur_map),
                });
                row_start_char = end_c;
                cur_display = tail_display;
                cur_map = tail_map;
                cur_cols = cur_display.chars().map(display_col_width).sum();
                last_break = None;
            } else {
                cur_map.push(cur_display.len());
                rows.push(VisualRow {
                    line_idx,
                    is_first: row_start_char == 0,
                    start_char: row_start_char,
                    end_char: char_idx,
                    display_text: std::mem::take(&mut cur_display),
                    char_to_display_byte: std::mem::take(&mut cur_map),
                });
                row_start_char = char_idx;
                cur_cols = 0;
                last_break = None;
            }
        }

        cur_map.push(cur_display.len());
        if emit_tab {
            cur_display.push_str("  ");
        } else if let Some(c) = emit_char {
            cur_display.push(c);
        }
        cur_cols += w;
        char_idx += 1;

        if ch.is_whitespace() && cur_cols >= max_cols / 3 {
            last_break = Some((char_idx - row_start_char, cur_display.len(), cur_cols));
        }
    }

    if !cur_map.is_empty() || rows.is_empty() {
        cur_map.push(cur_display.len());
        rows.push(VisualRow {
            line_idx,
            is_first: row_start_char == 0,
            start_char: row_start_char,
            end_char: char_idx,
            display_text: cur_display,
            char_to_display_byte: cur_map,
        });
    }
    rows
}

/// Multi-line UTF-8-safe Markdown editor buffer with text selection, cut/copy/paste,
/// bounded undo/redo, smart list & checklist continuation, indentation, and formatting helpers.
#[derive(Debug, Clone)]
pub struct EditorBuffer {
    pub lines: Vec<String>,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub selection_anchor: Option<(usize, usize)>,
    pub dirty: bool,
    pub rev: u64,
    undo_stack: VecDeque<EditorSnapshot>,
    redo_stack: VecDeque<EditorSnapshot>,
    undo_bytes: usize,
}

impl Default for EditorBuffer {
    fn default() -> Self {
        Self::new("")
    }
}

impl EditorBuffer {
    pub fn new(text: &str) -> Self {
        let lines = split_lines_capped(text);
        let last_line = lines.len().saturating_sub(1);
        let last_col = lines[last_line].chars().count();
        Self {
            lines,
            cursor_line: last_line,
            cursor_col: last_col,
            selection_anchor: None,
            dirty: false,
            rev: 1,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            undo_bytes: 0,
        }
    }

    pub fn load(&mut self, text: &str) {
        self.lines = split_lines_capped(text);
        self.cursor_line = 0;
        self.cursor_col = self.lines[0].chars().count();
        self.selection_anchor = None;
        self.dirty = false;
        self.rev = self.rev.wrapping_add(1);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.undo_bytes = 0;
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn total_bytes(&self) -> usize {
        self.lines.iter().map(String::len).sum::<usize>() + self.lines.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn word_and_char_counts(&self) -> (usize, usize) {
        let mut words = 0usize;
        let mut chars = 0usize;
        for l in &self.lines {
            words += l.split_whitespace().count();
            chars += l.chars().count();
        }
        (words, chars)
    }

    pub fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }

    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
    }

    /// Return ordered `((start_line, start_col), (end_line, end_col))` when selection is non-empty.
    pub fn selection_range(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.selection_anchor?;
        let cursor = (self.cursor_line, self.cursor_col);
        if anchor == cursor {
            None
        } else if anchor < cursor {
            Some((anchor, cursor))
        } else {
            Some((cursor, anchor))
        }
    }

    pub fn select_all(&mut self) {
        self.clamp_cursor();
        let last_line = self.lines.len().saturating_sub(1);
        let last_col = self.lines[last_line].chars().count();
        if last_line == 0 && last_col == 0 {
            self.selection_anchor = None;
            self.cursor_line = 0;
            self.cursor_col = 0;
        } else {
            self.selection_anchor = Some((0, 0));
            self.cursor_line = last_line;
            self.cursor_col = last_col;
        }
    }

    pub fn select_word_at(&mut self, line: usize, col: usize) {
        self.clamp_cursor();
        let line_idx = line.min(self.lines.len().saturating_sub(1));
        let chars: Vec<char> = self.lines[line_idx].chars().collect();
        if chars.is_empty() {
            self.set_cursor(line_idx, 0);
            return;
        }
        let pos = col.min(chars.len().saturating_sub(1));
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '-' || c == '#';
        let target_kind = is_word(chars[pos]);
        let mut start = pos;
        while start > 0 && is_word(chars[start - 1]) == target_kind {
            start -= 1;
        }
        let mut end = pos + 1;
        while end < chars.len() && is_word(chars[end]) == target_kind {
            end += 1;
        }
        self.selection_anchor = Some((line_idx, start));
        self.cursor_line = line_idx;
        self.cursor_col = end;
    }

    /// Return the selected UTF-8 substring across one or multiple lines.
    pub fn selected_text(&self) -> Option<String> {
        let ((sl, sc), (el, ec)) = self.selection_range()?;
        if sl >= self.lines.len() || el >= self.lines.len() {
            return None;
        }
        if sl == el {
            let line = &self.lines[sl];
            let sb = Self::byte_index(line, sc);
            let eb = Self::byte_index(line, ec);
            return Some(line[sb..eb].to_string());
        }
        let mut out = String::new();
        let first_line = &self.lines[sl];
        out.push_str(&first_line[Self::byte_index(first_line, sc)..]);
        for mid_line in &self.lines[(sl + 1)..el] {
            out.push('\n');
            out.push_str(mid_line);
        }
        out.push('\n');
        let last_line = &self.lines[el];
        out.push_str(&last_line[..Self::byte_index(last_line, ec)]);
        Some(out)
    }

    fn delete_selection_internal(&mut self) -> bool {
        let Some(((sl, sc), (el, ec))) = self.selection_range() else {
            return false;
        };
        if sl >= self.lines.len() || el >= self.lines.len() {
            self.selection_anchor = None;
            return false;
        }
        if sl == el {
            let line = &mut self.lines[sl];
            let sb = Self::byte_index(line, sc);
            let eb = Self::byte_index(line, ec);
            line.replace_range(sb..eb, "");
        } else {
            let tail = {
                let last = &self.lines[el];
                last[Self::byte_index(last, ec)..].to_string()
            };
            let first = &mut self.lines[sl];
            let sb = Self::byte_index(first, sc);
            first.truncate(sb);
            first.push_str(&tail);
            self.lines.drain((sl + 1)..=el);
        }
        self.cursor_line = sl;
        self.cursor_col = sc;
        self.selection_anchor = None;
        true
    }

    /// Zero-allocation `(removed_bytes, removed_lines)` for the active selection.
    fn selected_metrics(&self) -> (usize, usize) {
        let Some(((sl, sc), (el, ec))) = self.selection_range() else {
            return (0, 0);
        };
        if sl >= self.lines.len() || el >= self.lines.len() {
            return (0, 0);
        }
        if sl == el {
            let line = &self.lines[sl];
            let sb = Self::byte_index(line, sc);
            let eb = Self::byte_index(line, ec);
            return (eb.saturating_sub(sb), 0);
        }
        let first_line = &self.lines[sl];
        let mut bytes = first_line.len().saturating_sub(Self::byte_index(first_line, sc));
        for mid_line in &self.lines[(sl + 1)..el] {
            bytes += 1 + mid_line.len();
        }
        let last_line = &self.lines[el];
        bytes += 1 + Self::byte_index(last_line, ec);
        (bytes, el - sl)
    }

    pub fn delete_selection(&mut self) -> bool {
        self.clamp_cursor();
        if !self.has_selection() {
            return false;
        }
        self.push_undo();
        if self.delete_selection_internal() {
            self.mark_dirty();
            true
        } else {
            false
        }
    }

    pub fn cut_selection(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        self.delete_selection();
        Some(text)
    }

    fn push_undo(&mut self) {
        let est = EditorSnapshot::estimate_bytes(&self.lines);
        self.redo_stack.clear();
        self.undo_bytes = self.undo_stack.iter().map(|s| s.est_bytes).sum();
        if est > MAX_UNDO_BUDGET_BYTES {
            self.undo_stack.clear();
            self.undo_bytes = 0;
            return;
        }
        while self.undo_stack.len() >= MAX_UNDO_DEPTH
            || (self.undo_bytes.saturating_add(est) > MAX_UNDO_BUDGET_BYTES
                && !self.undo_stack.is_empty())
        {
            if let Some(evicted) = self.undo_stack.pop_front() {
                self.undo_bytes = self.undo_bytes.saturating_sub(evicted.est_bytes);
            }
        }
        self.undo_stack.push_back(EditorSnapshot {
            lines: self.lines.clone(),
            cursor_line: self.cursor_line,
            cursor_col: self.cursor_col,
            selection_anchor: self.selection_anchor,
            est_bytes: est,
        });
        self.undo_bytes = self.undo_bytes.saturating_add(est);
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.rev = self.rev.wrapping_add(1);
    }

    fn clamp_cursor(&mut self) {
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        if self.cursor_line >= self.lines.len() {
            self.cursor_line = self.lines.len() - 1;
        }
        let max_col = self.lines[self.cursor_line].chars().count();
        if self.cursor_col > max_col {
            self.cursor_col = max_col;
        }
        if let Some((al, ac)) = self.selection_anchor {
            let cl = al.min(self.lines.len() - 1);
            let cc = ac.min(self.lines[cl].chars().count());
            self.selection_anchor = Some((cl, cc));
        }
    }

    fn byte_index(line: &str, char_col: usize) -> usize {
        line.char_indices()
            .nth(char_col)
            .map(|(b, _)| b)
            .unwrap_or(line.len())
    }

    pub fn set_cursor(&mut self, line: usize, col: usize) {
        self.set_cursor_ext(line, col, false);
    }

    pub fn set_cursor_ext(&mut self, line: usize, col: usize, extend: bool) {
        self.clamp_cursor();
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some((self.cursor_line, self.cursor_col));
            }
        } else {
            self.selection_anchor = None;
        }
        self.cursor_line = line.min(self.lines.len().saturating_sub(1));
        self.cursor_col = col.min(self.lines[self.cursor_line].chars().count());
        if self.selection_anchor == Some((self.cursor_line, self.cursor_col)) {
            self.selection_anchor = None;
        }
    }

    pub fn insert_str(&mut self, s: &str) -> bool {
        if s.is_empty() {
            return false;
        }
        self.clamp_cursor();
        let (sel_bytes, removed_lines) = self.selected_metrics();
        if self
            .total_bytes()
            .saturating_sub(sel_bytes)
            .saturating_add(s.len())
            > MAX_NOTE_BYTES
        {
            return false;
        }
        let clean = s.replace("\r\n", "\n").replace('\r', "\n");
        let parts: Vec<&str> = clean.split('\n').collect();
        let added_lines = parts.len().saturating_sub(1);
        if self
            .lines
            .len()
            .saturating_sub(removed_lines)
            .saturating_add(added_lines)
            > MAX_NOTE_LINES
        {
            return false;
        }
        self.push_undo();
        self.delete_selection_internal();
        if parts.len() == 1 {
            let line = &mut self.lines[self.cursor_line];
            let bi = Self::byte_index(line, self.cursor_col);
            line.insert_str(bi, parts[0]);
            self.cursor_col += parts[0].chars().count();
        } else {
            let line = &mut self.lines[self.cursor_line];
            let bi = Self::byte_index(line, self.cursor_col);
            let tail = line.split_off(bi);
            line.push_str(parts[0]);
            let last = parts[parts.len() - 1];
            let mut inserted = Vec::with_capacity(added_lines);
            for mid in &parts[1..parts.len() - 1] {
                inserted.push((*mid).to_string());
            }
            inserted.push(format!("{last}{tail}"));
            let insert_at = self.cursor_line + 1;
            self.lines.splice(insert_at..insert_at, inserted);
            self.cursor_line += added_lines;
            self.cursor_col = last.chars().count();
        }
        self.mark_dirty();
        true
    }

    /// Enter with smart Markdown list / checklist / blockquote continuation.
    pub fn insert_newline_smart(&mut self) {
        self.clamp_cursor();
        if self.has_selection() {
            let (sel_bytes, removed_lines) = self.selected_metrics();
            if self.lines.len().saturating_sub(removed_lines).saturating_add(1) > MAX_NOTE_LINES
                || self
                    .total_bytes()
                    .saturating_sub(sel_bytes)
                    .saturating_add(1)
                    > MAX_NOTE_BYTES
            {
                return;
            }
            self.push_undo();
            self.delete_selection_internal();
            let current = self.lines[self.cursor_line].clone();
            let bi = Self::byte_index(&current, self.cursor_col);
            self.lines[self.cursor_line] = current[..bi].to_string();
            self.cursor_line += 1;
            self.cursor_col = 0;
            self.lines
                .insert(self.cursor_line, current[bi..].to_string());
            self.mark_dirty();
            return;
        }
        let current = self.lines[self.cursor_line].clone();
        let bi = Self::byte_index(&current, self.cursor_col);
        let before = &current[..bi];
        let after = &current[bi..];

        if after.trim().is_empty()
            && let Some(indent_only) = empty_list_prefix_indent(before)
        {
            self.push_undo();
            self.lines[self.cursor_line] = indent_only;
            self.cursor_col = self.lines[self.cursor_line].chars().count();
            self.mark_dirty();
            return;
        }

        let next_prefix = continuation_prefix(before);
        if self.lines.len() >= MAX_NOTE_LINES
            || self
                .total_bytes()
                .saturating_add(next_prefix.len() + 1)
                > MAX_NOTE_BYTES
        {
            return;
        }
        self.push_undo();
        self.lines[self.cursor_line] = before.to_string();
        self.cursor_line += 1;
        self.cursor_col = next_prefix.chars().count();
        self.lines
            .insert(self.cursor_line, format!("{next_prefix}{after}"));
        self.mark_dirty();
    }

    pub fn backspace(&mut self) {
        self.clamp_cursor();
        if self.delete_selection() {
            return;
        }
        if self.cursor_line == 0 && self.cursor_col == 0 {
            return;
        }
        self.push_undo();
        if self.cursor_col > 0 {
            let line = &mut self.lines[self.cursor_line];
            let end_b = Self::byte_index(line, self.cursor_col);
            let start_b = Self::byte_index(line, self.cursor_col - 1);
            line.replace_range(start_b..end_b, "");
            self.cursor_col -= 1;
        } else {
            let removed = self.lines.remove(self.cursor_line);
            self.cursor_line -= 1;
            self.cursor_col = self.lines[self.cursor_line].chars().count();
            self.lines[self.cursor_line].push_str(&removed);
        }
        self.mark_dirty();
    }

    pub fn delete_forward(&mut self) {
        self.clamp_cursor();
        if self.delete_selection() {
            return;
        }
        let cur_len = self.lines[self.cursor_line].chars().count();
        if self.cursor_col == cur_len && self.cursor_line + 1 >= self.lines.len() {
            return;
        }
        self.push_undo();
        if self.cursor_col < cur_len {
            let line = &mut self.lines[self.cursor_line];
            let start_b = Self::byte_index(line, self.cursor_col);
            let end_b = Self::byte_index(line, self.cursor_col + 1);
            line.replace_range(start_b..end_b, "");
        } else {
            let next = self.lines.remove(self.cursor_line + 1);
            self.lines[self.cursor_line].push_str(&next);
        }
        self.mark_dirty();
    }

    pub fn indent_line(&mut self, unindent: bool) {
        self.clamp_cursor();
        if unindent {
            let line = &self.lines[self.cursor_line];
            if !line.starts_with("  ") && !line.starts_with('\t') {
                return;
            }
            self.push_undo();
            let line = &mut self.lines[self.cursor_line];
            if let Some(rest) = line.strip_prefix("  ") {
                *line = rest.to_string();
                self.cursor_col = self.cursor_col.saturating_sub(2);
            } else if let Some(rest) = line.strip_prefix('\t') {
                *line = rest.to_string();
                self.cursor_col = self.cursor_col.saturating_sub(1);
            }
        } else {
            if self.total_bytes().saturating_add(2) > MAX_NOTE_BYTES {
                return;
            }
            self.push_undo();
            self.lines[self.cursor_line].insert_str(0, "  ");
            self.cursor_col += 2;
        }
        self.selection_anchor = None;
        self.mark_dirty();
    }

    /// Wrap current selection (or insert a placeholder pair) with inline Markdown delimiters.
    pub fn insert_inline_format(&mut self, prefix: &str, placeholder: &str, suffix: &str) {
        self.clamp_cursor();
        if let Some(sel) = self.selected_text() {
            let wrapped = format!("{prefix}{sel}{suffix}");
            self.insert_str(&wrapped);
            return;
        }
        let total = format!("{prefix}{placeholder}{suffix}");
        if self.total_bytes().saturating_add(total.len()) > MAX_NOTE_BYTES {
            return;
        }
        self.push_undo();
        let line = &mut self.lines[self.cursor_line];
        let bi = Self::byte_index(line, self.cursor_col);
        line.insert_str(bi, &total);
        let p_chars = prefix.chars().count();
        let ph_chars = placeholder.chars().count();
        self.selection_anchor = Some((self.cursor_line, self.cursor_col + p_chars));
        self.cursor_col += p_chars + ph_chars;
        self.mark_dirty();
    }

    /// Toggle a Markdown line prefix (e.g. `"# "`, `"- [ ] "`, `"- "`, `"> "`) on the current line.
    pub fn toggle_line_prefix(&mut self, prefix: &str) {
        self.clamp_cursor();
        let has_prefix = self.lines[self.cursor_line].starts_with(prefix);
        if !has_prefix && self.total_bytes().saturating_add(prefix.len()) > MAX_NOTE_BYTES {
            return;
        }
        self.push_undo();
        let line = &mut self.lines[self.cursor_line];
        if let Some(rest) = line.strip_prefix(prefix) {
            *line = rest.to_string();
            self.cursor_col = self.cursor_col.saturating_sub(prefix.chars().count());
        } else {
            line.insert_str(0, prefix);
            self.cursor_col += prefix.chars().count();
        }
        self.selection_anchor = None;
        self.mark_dirty();
    }

    pub fn insert_code_block(&mut self) {
        if self.insert_str("\n```\n\n```\n") && self.cursor_line >= 2 {
            self.cursor_line -= 2;
            self.cursor_col = 0;
        }
    }

    pub fn replace_content_preserving_undo(&mut self, new_text: &str) {
        self.push_undo();
        self.lines = split_lines_capped(new_text);
        self.selection_anchor = None;
        self.clamp_cursor();
        self.mark_dirty();
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop_back() else {
            return false;
        };
        self.undo_bytes = self.undo_bytes.saturating_sub(prev.est_bytes);
        let cur_est = EditorSnapshot::estimate_bytes(&self.lines);
        self.redo_stack.push_back(EditorSnapshot {
            lines: self.lines.clone(),
            cursor_line: self.cursor_line,
            cursor_col: self.cursor_col,
            selection_anchor: self.selection_anchor,
            est_bytes: cur_est,
        });
        self.lines = prev.lines;
        self.cursor_line = prev.cursor_line;
        self.cursor_col = prev.cursor_col;
        self.selection_anchor = prev.selection_anchor;
        self.mark_dirty();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop_back() else {
            return false;
        };
        let cur_est = EditorSnapshot::estimate_bytes(&self.lines);
        self.undo_stack.push_back(EditorSnapshot {
            lines: self.lines.clone(),
            cursor_line: self.cursor_line,
            cursor_col: self.cursor_col,
            selection_anchor: self.selection_anchor,
            est_bytes: cur_est,
        });
        self.undo_bytes = self.undo_bytes.saturating_add(cur_est);
        self.lines = next.lines;
        self.cursor_line = next.cursor_line;
        self.cursor_col = next.cursor_col;
        self.selection_anchor = next.selection_anchor;
        self.mark_dirty();
        true
    }

    fn prepare_move(&mut self, extend: bool) {
        self.clamp_cursor();
        if extend && self.selection_anchor.is_none() {
            self.selection_anchor = Some((self.cursor_line, self.cursor_col));
        }
    }

    fn finish_move(&mut self, extend: bool) {
        if !extend || self.selection_anchor == Some((self.cursor_line, self.cursor_col)) {
            self.selection_anchor = None;
        }
    }

    pub fn move_left(&mut self) {
        self.move_left_ext(false);
    }

    pub fn move_left_ext(&mut self, extend: bool) {
        self.clamp_cursor();
        if !extend
            && let Some(((sl, sc), _)) = self.selection_range()
        {
            self.cursor_line = sl;
            self.cursor_col = sc;
            self.selection_anchor = None;
            return;
        }
        self.prepare_move(extend);
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        } else if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.cursor_col = self.lines[self.cursor_line].chars().count();
        }
        self.finish_move(extend);
    }

    pub fn move_right(&mut self) {
        self.move_right_ext(false);
    }

    pub fn move_right_ext(&mut self, extend: bool) {
        self.clamp_cursor();
        if !extend
            && let Some((_, (el, ec))) = self.selection_range()
        {
            self.cursor_line = el;
            self.cursor_col = ec;
            self.selection_anchor = None;
            return;
        }
        self.prepare_move(extend);
        let cur_len = self.lines[self.cursor_line].chars().count();
        if self.cursor_col < cur_len {
            self.cursor_col += 1;
        } else if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.cursor_col = 0;
        }
        self.finish_move(extend);
    }

    pub fn move_up(&mut self) {
        self.move_up_ext(false);
    }

    pub fn move_up_ext(&mut self, extend: bool) {
        self.prepare_move(extend);
        if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.clamp_cursor();
        }
        self.finish_move(extend);
    }

    pub fn move_down(&mut self) {
        self.move_down_ext(false);
    }

    pub fn move_down_ext(&mut self, extend: bool) {
        self.prepare_move(extend);
        if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.clamp_cursor();
        }
        self.finish_move(extend);
    }

    pub fn move_home(&mut self) {
        self.move_home_ext(false);
    }

    pub fn move_home_ext(&mut self, extend: bool) {
        self.prepare_move(extend);
        self.cursor_col = 0;
        self.finish_move(extend);
    }

    pub fn move_end(&mut self) {
        self.move_end_ext(false);
    }

    pub fn move_end_ext(&mut self, extend: bool) {
        self.prepare_move(extend);
        self.cursor_col = self.lines[self.cursor_line].chars().count();
        self.finish_move(extend);
    }

    pub fn move_page(&mut self, delta: isize) {
        self.move_page_ext(delta, false);
    }

    pub fn move_page_ext(&mut self, delta: isize, extend: bool) {
        self.prepare_move(extend);
        let next = self
            .cursor_line
            .saturating_add_signed(delta)
            .min(self.lines.len().saturating_sub(1));
        self.cursor_line = next;
        self.clamp_cursor();
        self.finish_move(extend);
    }
}

fn split_lines_capped(text: &str) -> Vec<String> {
    let norm = text.replace("\r\n", "\n").replace('\r', "\n");
    if norm.is_empty() {
        vec![String::new()]
    } else {
        norm.split('\n')
            .take(MAX_NOTE_LINES)
            .map(String::from)
            .collect()
    }
}

fn empty_list_prefix_indent(before: &str) -> Option<String> {
    let indent_len = before.len() - before.trim_start().len();
    let trimmed = &before[indent_len..];
    if matches!(
        trimmed,
        "- [ ] "
            | "- [ ]"
            | "- [x] "
            | "- [X] "
            | "* [ ] "
            | "* [ ]"
            | "* [x] "
            | "* [X] "
            | "- "
            | "* "
            | "+ "
            | "> "
    ) {
        return Some(before[..indent_len].to_string());
    }
    let no_trail = trimmed.trim_end();
    if let Some(num) = no_trail.strip_suffix('.')
        && !num.is_empty()
        && num.len() <= 4
        && num.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(before[..indent_len].to_string());
    }
    None
}

fn continuation_prefix(before: &str) -> String {
    let indent_len = before.len() - before.trim_start().len();
    let indent = &before[..indent_len];
    let rest = &before[indent_len..];
    if rest.starts_with("- [ ] ") || rest.starts_with("- [x] ") || rest.starts_with("- [X] ") {
        return format!("{indent}- [ ] ");
    }
    if rest.starts_with("* [ ] ") || rest.starts_with("* [x] ") || rest.starts_with("* [X] ") {
        return format!("{indent}* [ ] ");
    }
    if rest.starts_with("- ") {
        return format!("{indent}- ");
    }
    if rest.starts_with("* ") {
        return format!("{indent}* ");
    }
    if rest.starts_with("> ") {
        return format!("{indent}> ");
    }
    if let Some(dot) = rest.find(". ")
        && dot > 0
        && dot <= 4
        && let Ok(n) = rest[..dot].parse::<u32>()
    {
        return format!("{indent}{}. ", n.saturating_add(1));
    }
    indent.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_enter_continues_checklists_and_numbered_lists_and_exits_on_empty() {
        let mut ed = EditorBuffer::new("- [ ] Buy milk");
        ed.insert_newline_smart();
        assert_eq!(ed.lines, vec!["- [ ] Buy milk", "- [ ] "]);

        ed.insert_newline_smart();
        assert_eq!(ed.lines, vec!["- [ ] Buy milk", ""]);

        let mut ed2 = EditorBuffer::new("1. First");
        ed2.insert_newline_smart();
        assert_eq!(ed2.lines, vec!["1. First", "2. "]);
        ed2.insert_newline_smart();
        assert_eq!(ed2.lines, vec!["1. First", ""]);

        let mut ed3 = EditorBuffer::new("* [ ] Task");
        ed3.insert_newline_smart();
        assert_eq!(ed3.lines, vec!["* [ ] Task", "* [ ] "]);
        ed3.insert_newline_smart();
        assert_eq!(ed3.lines, vec!["* [ ] Task", ""]);
    }

    #[test]
    fn undo_redo_utf8_editing_and_formatting_work() {
        let mut ed = EditorBuffer::new("Café");
        ed.insert_str(" ☕");
        assert_eq!(ed.text(), "Café ☕");
        ed.backspace();
        assert_eq!(ed.text(), "Café ");
        assert!(ed.undo());
        assert_eq!(ed.text(), "Café ☕");
        assert!(ed.redo());
        assert_eq!(ed.text(), "Café ");

        ed.toggle_line_prefix("# ");
        assert_eq!(ed.text(), "# Café ");
        ed.toggle_line_prefix("# ");
        assert_eq!(ed.text(), "Café ");
    }

    #[test]
    fn indent_unindent_noop_does_not_dirty_and_undo_budget_caps_memory() {
        let mut ed = EditorBuffer::new("plain");
        ed.indent_line(true);
        assert!(!ed.dirty);
        assert!(!ed.can_undo());

        let huge_newlines = "\n".repeat(MAX_NOTE_LINES + 500);
        assert!(!ed.insert_str(&huge_newlines));
    }

    #[test]
    fn selection_cut_copy_replace_word_select_and_wrap_format_work() {
        let mut ed = EditorBuffer::new("Hello RenkuOS\nSecond line");
        ed.set_cursor(0, 6);
        for _ in 0..7 {
            ed.move_right_ext(true);
        }
        assert_eq!(ed.selected_text().as_deref(), Some("RenkuOS"));

        // Wrapping inline format wraps the active selection cleanly
        ed.insert_inline_format("**", "bold", "**");
        assert_eq!(ed.lines[0], "Hello **RenkuOS**");
        assert!(!ed.has_selection());

        // Double-click word selection + cut + paste replacement
        ed.select_word_at(1, 2);
        assert_eq!(ed.selected_text().as_deref(), Some("Second"));
        assert_eq!(ed.cut_selection().as_deref(), Some("Second"));
        assert_eq!(ed.lines[1], " line");

        // Multi-line select all & replace
        ed.select_all();
        assert_eq!(ed.selected_text().as_deref(), Some("Hello **RenkuOS**\n line"));
        ed.insert_str("Fresh");
        assert_eq!(ed.text(), "Fresh");
    }

    #[test]
    fn visual_row_wrapping_preserves_char_and_tab_byte_mapping() {
        let rows = wrap_line_visual_rows(2, "\tHello world from RenkuOS Notes", 18);
        assert!(rows.len() >= 2);
        assert!(rows[0].is_first);
        assert!(!rows[1].is_first);
        // Tab expands to 2 spaces -> char col 1 maps to display byte 2
        assert_eq!(rows[0].display_byte_for_col(0), 0);
        assert_eq!(rows[0].display_byte_for_col(1), 2);
        assert_eq!(rows[0].col_for_display_byte(2), 1);

        // Full ANSI CSI sequence stripped without leaking `[31m`
        let ansi_rows = wrap_line_visual_rows(0, "\x1B[31mRed\x1B[0m", 40);
        assert_eq!(ansi_rows[0].display_text, "Red");
    }
}
