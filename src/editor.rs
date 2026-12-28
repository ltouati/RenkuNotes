// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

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

/// Multi-line UTF-8-safe Markdown editor buffer with bounded undo/redo, smart list &
/// checklist continuation, indentation, and formatting helpers.
#[derive(Debug, Clone)]
pub struct EditorBuffer {
    pub lines: Vec<String>,
    pub cursor_line: usize,
    pub cursor_col: usize,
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
    }

    fn byte_index(line: &str, char_col: usize) -> usize {
        line.char_indices()
            .nth(char_col)
            .map(|(b, _)| b)
            .unwrap_or(line.len())
    }

    pub fn set_cursor(&mut self, line: usize, col: usize) {
        self.cursor_line = line.min(self.lines.len().saturating_sub(1));
        self.cursor_col = col.min(self.lines[self.cursor_line].chars().count());
    }

    pub fn insert_str(&mut self, s: &str) -> bool {
        if s.is_empty() || self.total_bytes().saturating_add(s.len()) > MAX_NOTE_BYTES {
            return false;
        }
        let clean = s.replace("\r\n", "\n").replace('\r', "\n");
        let parts: Vec<&str> = clean.split('\n').collect();
        let added_lines = parts.len().saturating_sub(1);
        if self.lines.len().saturating_add(added_lines) > MAX_NOTE_LINES {
            return false;
        }
        self.clamp_cursor();
        self.push_undo();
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
        let current = self.lines[self.cursor_line].clone();
        let bi = Self::byte_index(&current, self.cursor_col);
        let before = &current[..bi];
        let after = &current[bi..];

        // If cursor is at the end of an empty list prefix (e.g. "- [ ] ", "* [ ] ", "2. ", "- "), clear it!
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
        self.mark_dirty();
    }

    /// Insert an inline Markdown delimiter pair (`**bold**`, `*italic*`, `` `code` ``)
    /// and place the cursor inside it.
    pub fn insert_inline_format(&mut self, prefix: &str, placeholder: &str, suffix: &str) {
        let total = format!("{prefix}{placeholder}{suffix}");
        if self.total_bytes().saturating_add(total.len()) > MAX_NOTE_BYTES {
            return;
        }
        self.clamp_cursor();
        self.push_undo();
        let line = &mut self.lines[self.cursor_line];
        let bi = Self::byte_index(line, self.cursor_col);
        line.insert_str(bi, &total);
        self.cursor_col += prefix.chars().count() + placeholder.chars().count();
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
            est_bytes: cur_est,
        });
        self.lines = prev.lines;
        self.cursor_line = prev.cursor_line;
        self.cursor_col = prev.cursor_col;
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
            est_bytes: cur_est,
        });
        self.undo_bytes = self.undo_bytes.saturating_add(cur_est);
        self.lines = next.lines;
        self.cursor_line = next.cursor_line;
        self.cursor_col = next.cursor_col;
        self.mark_dirty();
        true
    }

    pub fn move_left(&mut self) {
        self.clamp_cursor();
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        } else if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.cursor_col = self.lines[self.cursor_line].chars().count();
        }
    }

    pub fn move_right(&mut self) {
        self.clamp_cursor();
        let cur_len = self.lines[self.cursor_line].chars().count();
        if self.cursor_col < cur_len {
            self.cursor_col += 1;
        } else if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.cursor_col = 0;
        }
    }

    pub fn move_up(&mut self) {
        self.clamp_cursor();
        if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.clamp_cursor();
        }
    }

    pub fn move_down(&mut self) {
        self.clamp_cursor();
        if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.clamp_cursor();
        }
    }

    pub fn move_home(&mut self) {
        self.cursor_col = 0;
    }

    pub fn move_end(&mut self) {
        self.clamp_cursor();
        self.cursor_col = self.lines[self.cursor_line].chars().count();
    }

    pub fn move_page(&mut self, delta: isize) {
        self.clamp_cursor();
        let next = self
            .cursor_line
            .saturating_add_signed(delta)
            .min(self.lines.len().saturating_sub(1));
        self.cursor_line = next;
        self.clamp_cursor();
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

        // Second Enter on empty checklist prefix clears the prefix cleanly
        ed.insert_newline_smart();
        assert_eq!(ed.lines, vec!["- [ ] Buy milk", ""]);

        // Numbered list increments automatically and exits on empty
        let mut ed2 = EditorBuffer::new("1. First");
        ed2.insert_newline_smart();
        assert_eq!(ed2.lines, vec!["1. First", "2. "]);
        ed2.insert_newline_smart();
        assert_eq!(ed2.lines, vec!["1. First", ""]);

        // Star checklist exits cleanly on empty
        let mut ed3 = EditorBuffer::new("* [ ] Task");
        ed3.insert_newline_smart();
        assert_eq!(ed3.lines, vec!["* [ ] Task", "* [ ] "]);
        ed3.insert_newline_smart();
        assert_eq!(ed3.lines, vec!["* [ ] Task", ""]);
    }

    #[test]
    fn indent_unindent_noop_does_not_dirty_and_undo_budget_caps_memory() {
        let mut ed = EditorBuffer::new("plain");
        ed.indent_line(true);
        assert!(!ed.dirty);
        assert!(!ed.can_undo());

        // Line cap prevents multi-million line amplification
        let huge_newlines = "\n".repeat(MAX_NOTE_LINES + 500);
        assert!(!ed.insert_str(&huge_newlines));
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
}
