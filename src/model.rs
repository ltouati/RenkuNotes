// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::path::PathBuf;

/// Maximum length of a single sanitized display string.
pub const MAX_DISPLAY_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Edit,
    Split,
    Preview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderFilter {
    AllNotes,
    Pinned,
    Folder(String),
    Tag(String),
    Trash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteMeta {
    pub path: PathBuf,
    /// Relative folder name inside the vault (`""` for root notes, or `"Work"`).
    pub folder: String,
    pub title: String,
    pub snippet: String,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub in_trash: bool,
    /// True for standalone files opened outside the vault via File -> Open / CLI.
    pub external: bool,
    pub modified_epoch: u64,
    pub word_count: usize,
}

impl NoteMeta {
    pub fn matches_filter(&self, filter: &FolderFilter, query_lower: &str) -> bool {
        let folder_ok = match filter {
            FolderFilter::AllNotes => !self.in_trash,
            FolderFilter::Pinned => !self.in_trash && self.pinned,
            FolderFilter::Folder(f) => !self.in_trash && self.folder.eq_ignore_ascii_case(f),
            FolderFilter::Tag(t) => {
                !self.in_trash && self.tags.iter().any(|tag| tag.eq_ignore_ascii_case(t))
            }
            FolderFilter::Trash => self.in_trash,
        };
        if !folder_ok {
            return false;
        }
        let query = query_lower.to_lowercase();
        if query.is_empty() {
            return true;
        }
        self.title.to_lowercase().contains(&query)
            || self.snippet.to_lowercase().contains(&query)
            || self.folder.to_lowercase().contains(&query)
            || self
                .tags
                .iter()
                .any(|t| t.to_lowercase().contains(&query))
    }
}

/// Returns true for dangerous control / Unicode BiDi / invisible tag characters.
pub fn is_unsafe_display_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{061C}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{FEFF}'
                | '\u{E0000}'..='\u{E007F}'
        )
}

/// Strip ANSI escapes, control chars, BiDi overrides, BOM, and Unicode Tag chars.
pub fn sanitize_display_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(MAX_DISPLAY_BYTES));
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if out.len() >= MAX_DISPLAY_BYTES {
            break;
        }
        if ch == '\x1B' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                    continue;
                }
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1B' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                    continue;
                }
                _ => continue,
            }
        }
        if ch == '\t' {
            if out.len() + 2 > MAX_DISPLAY_BYTES {
                break;
            }
            out.push_str("  ");
            continue;
        }
        if is_unsafe_display_char(ch) {
            continue;
        }
        if out.len() + ch.len_utf8() > MAX_DISPLAY_BYTES {
            break;
        }
        out.push(ch);
    }
    out
}

/// Sanitize a user-entered folder name to prevent path traversal, hidden dot-folders,
/// or collisions with `.Trash` / `.renku-notes-meta.json`.
pub fn sanitize_folder_name(raw: &str) -> Option<String> {
    let clean = sanitize_display_text(raw);
    let filtered: String = clean
        .chars()
        .filter(|&c| c != '/' && c != '\\' && c != ':')
        .collect();
    let stripped = filtered
        .trim()
        .trim_start_matches(|c: char| c == '.' || c.is_whitespace())
        .trim();
    let final_name: String = stripped.chars().take(48).collect();
    let final_name = final_name.trim().to_string();
    if final_name.is_empty()
        || final_name == "."
        || final_name == ".."
        || final_name.starts_with('.')
        || final_name.eq_ignore_ascii_case("trash") && raw.trim().starts_with('.')
    {
        None
    } else {
        Some(final_name)
    }
}

/// Turn a note title into a safe `.md` filename stem.
pub fn slugify_filename(title: &str) -> String {
    let clean = sanitize_display_text(title);
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in clean.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch.is_whitespace() || matches!(ch, '-' | '_')) && !prev_dash && !out.is_empty()
        {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "untitled-note".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Strip ANSI CSI/OSC/DCS/APC/PM/SOS escape sequences and unsafe control/BiDi/Tag
/// characters from multiline text while preserving `\n` (including blank lines) and `\t`.
pub fn sanitize_multiline_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1B' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                    continue;
                }
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1B' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                    continue;
                }
                _ => continue,
            }
        }
        if ch == '\r' {
            continue;
        }
        if ch == '\n' || ch == '\t' || !is_unsafe_display_char(ch) {
            out.push(ch);
        }
    }
    out
}

/// Strip simple inline Markdown formatting markers (`**`, `__`, `` ` ``, `~~`,
/// `[label](url)` -> `label`) in strict linear $O(N)$ time for note list snippets/titles.
pub fn strip_inline_markdown(input: &str) -> String {
    const LOOKAHEAD: usize = 2048;
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut no_more_link = false;
    while i < bytes.len() {
        if input[i..].starts_with("**") || input[i..].starts_with("__") || input[i..].starts_with("~~") {
            i += 2;
            continue;
        }
        if bytes[i] == b'`' || bytes[i] == b'*' {
            i += 1;
            continue;
        }
        if !no_more_link && bytes[i] == b'[' {
            let mut tail_end = (i + 1 + LOOKAHEAD).min(input.len());
            while tail_end > i + 1 && !input.is_char_boundary(tail_end) {
                tail_end -= 1;
            }
            let tail = &input[i + 1..tail_end];
            if let Some(mid) = tail.find("](") {
                let label = &tail[..mid];
                if !label.contains('[') && !label.contains(']') {
                    let after_mid = &tail[mid + 2..];
                    if let Some(close) = after_mid.find(')') {
                        out.push_str(label);
                        i += mid + close + 4;
                        continue;
                    }
                }
            } else if tail_end == input.len() {
                no_more_link = true;
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Derive `(title, snippet, word_count)` from Markdown note content.
pub fn extract_title_and_snippet(content: &str, fallback_stem: &str) -> (String, String, usize) {
    let word_count = content.split_whitespace().count();
    let mut title = String::new();
    let mut snippet = String::new();
    let mut in_fence = false;

    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        let cleaned = if !in_fence {
            let mut s = trimmed;
            if s.starts_with('#') {
                s = s.trim_start_matches('#').trim_start();
            }
            for prefix in [
                "- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "* [X] ", "- ", "* ", "+ ",
                "> ",
            ] {
                if let Some(rest) = s.strip_prefix(prefix) {
                    s = rest.trim_start();
                    break;
                }
            }
            s.trim()
        } else {
            trimmed
        };
        let safe = sanitize_display_text(cleaned);
        if safe.is_empty() {
            continue;
        }
        if title.is_empty() {
            let prose_title = strip_inline_markdown(&safe);
            title = prose_title.chars().take(80).collect();
        } else if snippet.is_empty() {
            let prose = strip_inline_markdown(&safe);
            snippet = prose.chars().take(120).collect();
            break;
        }
    }

    if title.is_empty() {
        title = sanitize_display_text(fallback_stem);
        if title.is_empty() {
            title = "Untitled Note".to_string();
        }
    }
    (title, snippet, word_count)
}

/// Extract sorted unique inline `#tags` from Markdown, ignoring fenced code blocks
/// and `#` headings.
pub fn extract_inline_tags(content: &str) -> Vec<String> {
    let mut tags = BTreeSet::new();
    let mut in_fence = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut in_inline_code = false;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                in_inline_code = !in_inline_code;
                i += 1;
                continue;
            }
            if !in_inline_code && bytes[i] == b'#' {
                let boundary_ok = i == 0 || bytes[i - 1].is_ascii_whitespace();
                if boundary_ok && i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
                    let start = i + 1;
                    let mut end = start;
                    while end < bytes.len()
                        && (bytes[end].is_ascii_alphanumeric()
                            || bytes[end] == b'-'
                            || bytes[end] == b'_')
                    {
                        end += 1;
                    }
                    let tag = line[start..end].to_ascii_lowercase();
                    if !tag.is_empty() && tag.len() <= 32 {
                        tags.insert(tag);
                    }
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
    }
    tags.into_iter().take(24).collect()
}

/// Compute a safe, finite HiDPI scale factor in `[1.0, 2.0]`.
pub fn safe_ui_scale(plain_font_size: f32) -> f32 {
    if !plain_font_size.is_finite() || plain_font_size <= 0.0 {
        return 1.0;
    }
    (plain_font_size / 12.0).clamp(1.0, 2.0)
}

/// Format an epoch timestamp as a compact human date (`YYYY-MM-DD HH:MM`).
pub fn format_epoch_short(epoch_secs: u64) -> String {
    if epoch_secs == 0 {
        return "—".to_string();
    }
    // Civil date from Unix days (Howard Hinnant's algorithm, pure integer arithmetic)
    let days = (epoch_secs / 86_400) as i64;
    let rem = epoch_secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_title_snippet_and_inline_tags_ignoring_code_blocks() {
        let md = "\
# RenkuOS Release Plan

Track #renku and #haiku-dev milestones.
```rust
let fake = \"#not_a_tag\";
```
- [ ] Verify #e2e_tests
";
        let (title, snippet, wc) = extract_title_and_snippet(md, "plan");
        assert_eq!(title, "RenkuOS Release Plan");
        assert_eq!(snippet, "Track #renku and #haiku-dev milestones.");
        assert!(wc >= 10);

        let tags = extract_inline_tags(md);
        assert_eq!(tags, vec!["e2e_tests", "haiku-dev", "renku"]);
    }

    #[test]
    fn sanitizes_folder_names_and_slugifies_filenames() {
        assert_eq!(sanitize_folder_name("../evil/dir"), Some("evildir".to_string()));
        assert_eq!(sanitize_folder_name("/.Trash"), Some("Trash".to_string()));
        assert_eq!(sanitize_folder_name("/.hidden"), Some("hidden".to_string()));
        assert_eq!(sanitize_folder_name(". .Trash"), None);
        assert_eq!(sanitize_folder_name("..."), None);
        assert_eq!(sanitize_folder_name("Work Notes"), Some("Work Notes".to_string()));
        assert_eq!(slugify_filename("My 2026 Plan!!"), "my-2026-plan");
        assert_eq!(slugify_filename("   "), "untitled-note");
        assert_eq!(safe_ui_scale(f32::NAN), 1.0);
        assert_eq!(format_epoch_short(1_766_937_600), "2025-12-28 16:00");
    }

    #[test]
    fn preserves_bold_title_skips_inline_code_tags_and_matches_unicode_search() {
        let (title, snippet, _) = extract_title_and_snippet(
            "# Title\n\nWrite in **clean** `Markdown` with [links](https://renkuos.org)",
            "fb",
        );
        assert_eq!(title, "Title");
        assert_eq!(snippet, "Write in clean Markdown with links");

        let (title2, _, _) = extract_title_and_snippet("**Important** note\n\nBody", "fb");
        assert_eq!(title2, "Important note");

        let tags = extract_inline_tags("Use `#not_a_tag` here, real #renku here");
        assert_eq!(tags, vec!["renku"]);

        let meta = NoteMeta {
            path: PathBuf::from("/notes/cafe.md"),
            folder: String::new(),
            title: "Café Übersicht".to_string(),
            snippet: String::new(),
            tags: Vec::new(),
            pinned: false,
            in_trash: false,
            external: false,
            modified_epoch: 0,
            word_count: 2,
        };
        assert!(meta.matches_filter(&FolderFilter::AllNotes, "café"));
        assert!(meta.matches_filter(&FolderFilter::AllNotes, "übersicht"));

        // Linear-time strip_inline_markdown on adversarial `[` and `[a](b` inputs + nested `]`
        let evil1 = "[".repeat(128 * 1024);
        assert_eq!(strip_inline_markdown(&evil1).len(), evil1.len());
        let evil2 = "[a](b".repeat(32 * 1024);
        assert_eq!(strip_inline_markdown(&evil2).len(), evil2.len());
        assert_eq!(
            strip_inline_markdown("[v1] notes [link](https://renkuos.org)"),
            "[v1] notes link"
        );

        // Multiline sanitizer strips full CSI/OSC/BiDi while preserving blank lines and tabs
        assert_eq!(
            sanitize_multiline_text("\n\t\x1B[31mred\x1B[0m\n\x1B]52;c;evil\x07\u{202E}ok\n"),
            "\n\tred\nok\n"
        );
    }
}
