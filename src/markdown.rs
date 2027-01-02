// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use crate::model::{is_unsafe_display_char, sanitize_display_text};

const MAX_INLINE_LOOKAHEAD_BYTES: usize = 2048;

/// Inline Markdown span for rich Preview rendering and HTML export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdSpan {
    Text(String),
    Bold(String),
    Italic(String),
    Code(String),
    Strike(String),
    Tag(String),
    Link { label: String, url: String },
}

/// Block-level Markdown element. Checklist items store their 0-based `line_idx`
/// so clicking a checkbox in Preview/Split toggles the exact Markdown source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading { level: u8, spans: Vec<MdSpan> },
    Paragraph(Vec<MdSpan>),
    Checklist { line_idx: usize, checked: bool, spans: Vec<MdSpan> },
    BulletItem(Vec<MdSpan>),
    OrderedItem { number: String, spans: Vec<MdSpan> },
    Quote(Vec<MdSpan>),
    CodeBlock { lang: String, code: String },
    Rule,
}

/// Parse Markdown into structured blocks (pure safe Rust, linear time).
pub fn parse_markdown(src: &str) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block ```lang
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim().chars().take(24).collect::<String>();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1; // consume closing ```
            }
            blocks.push(MdBlock::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // Horizontal rule
        if is_horizontal_rule(trimmed) {
            blocks.push(MdBlock::Rule);
            i += 1;
            continue;
        }

        // ATX Heading (# .. ######)
        if let Some((level, rest)) = parse_heading(trimmed) {
            blocks.push(MdBlock::Heading {
                level,
                spans: parse_inline(rest),
            });
            i += 1;
            continue;
        }

        // Checklist item: `- [ ] text` or `- [x] text` or `* [X] text`
        if let Some((checked, rest)) = parse_checklist(trimmed) {
            blocks.push(MdBlock::Checklist {
                line_idx: i,
                checked,
                spans: parse_inline(rest),
            });
            i += 1;
            continue;
        }

        // Unordered bullet
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            blocks.push(MdBlock::BulletItem(parse_inline(rest.trim_start())));
            i += 1;
            continue;
        }

        // Ordered list `1. text`
        if let Some((num, rest)) = parse_ordered_item(trimmed) {
            blocks.push(MdBlock::OrderedItem {
                number: num.to_string(),
                spans: parse_inline(rest),
            });
            i += 1;
            continue;
        }

        // Blockquote `> text`
        if let Some(rest) = trimmed.strip_prefix('>') {
            blocks.push(MdBlock::Quote(parse_inline(rest.trim_start())));
            i += 1;
            continue;
        }

        // Paragraph: merge consecutive plain lines
        let mut para = String::from(trimmed);
        i += 1;
        while i < lines.len() {
            let next = lines[i].trim();
            if next.is_empty()
                || next.starts_with("```")
                || next.starts_with('#')
                || next.starts_with('>')
                || is_horizontal_rule(next)
                || parse_checklist(next).is_some()
                || next.starts_with("- ")
                || next.starts_with("* ")
                || next.starts_with("+ ")
                || parse_ordered_item(next).is_some()
            {
                break;
            }
            para.push(' ');
            para.push_str(next);
            i += 1;
        }
        blocks.push(MdBlock::Paragraph(parse_inline(&para)));
    }

    blocks
}

/// Toggle `- [ ]` <-> `- [x]` on `line_idx` (0-based) in Markdown source, preserving
/// original line endings (`\r\n` vs `\n`) and trailing blank lines verbatim.
pub fn toggle_checklist_line(content: &str, line_idx: usize) -> Option<String> {
    let mut cur_line = 0usize;
    let mut line_start = 0usize;
    let bytes = content.as_bytes();
    while line_start <= bytes.len() {
        let mut line_end = line_start;
        while line_end < bytes.len() && bytes[line_end] != b'\n' && bytes[line_end] != b'\r' {
            line_end += 1;
        }
        if cur_line == line_idx {
            let line = &content[line_start..line_end];
            let indent_len = line.len() - line.trim_start().len();
            let indent = &line[..indent_len];
            let rest = &line[indent_len..];
            let updated = if let Some(after) = rest
                .strip_prefix("- [ ]")
                .or_else(|| rest.strip_prefix("* [ ]"))
            {
                let marker = &rest[..1];
                format!("{indent}{marker} [x]{after}")
            } else {
                let after = rest
                    .strip_prefix("- [x]")
                    .or_else(|| rest.strip_prefix("- [X]"))
                    .or_else(|| rest.strip_prefix("* [x]"))
                    .or_else(|| rest.strip_prefix("* [X]"))?;
                let marker = &rest[..1];
                format!("{indent}{marker} [ ]{after}")
            };
            let mut out = String::with_capacity(content.len() + 4);
            out.push_str(&content[..line_start]);
            out.push_str(&updated);
            out.push_str(&content[line_end..]);
            return Some(out);
        }
        if line_end >= bytes.len() {
            break;
        }
        if bytes[line_end] == b'\r' && bytes.get(line_end + 1) == Some(&b'\n') {
            line_start = line_end + 2;
        } else {
            line_start = line_end + 1;
        }
        cur_line += 1;
    }
    None
}

fn is_horizontal_rule(s: &str) -> bool {
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
}

fn parse_heading(s: &str) -> Option<(u8, &str)> {
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = s.get(hashes..)?;
    if rest.starts_with(' ') || rest.is_empty() {
        Some((hashes as u8, rest.trim()))
    } else {
        None
    }
}

fn parse_checklist(s: &str) -> Option<(bool, &str)> {
    if let Some(rest) = s
        .strip_prefix("- [ ] ")
        .or_else(|| s.strip_prefix("* [ ] "))
    {
        return Some((false, rest));
    }
    if let Some(rest) = s
        .strip_prefix("- [x] ")
        .or_else(|| s.strip_prefix("- [X] "))
        .or_else(|| s.strip_prefix("* [x] "))
        .or_else(|| s.strip_prefix("* [X] "))
    {
        return Some((true, rest));
    }
    if s == "- [ ]" || s == "* [ ]" {
        return Some((false, ""));
    }
    if s == "- [x]" || s == "- [X]" || s == "* [x]" || s == "* [X]" {
        return Some((true, ""));
    }
    None
}

fn parse_ordered_item(s: &str) -> Option<(&str, &str)> {
    let dot_pos = s.find(". ")?;
    if dot_pos == 0 || dot_pos > 4 {
        return None;
    }
    let num = &s[..dot_pos];
    if num.bytes().all(|b| b.is_ascii_digit()) {
        Some((num, s[dot_pos + 2..].trim_start()))
    } else {
        None
    }
}

fn bounded_tail(text: &str, start: usize) -> &str {
    let max_end = start.saturating_add(MAX_INLINE_LOOKAHEAD_BYTES).min(text.len());
    let mut end = max_end;
    while end > start && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[start..end]
}

/// Strictly linear-time $O(N)$ inline Markdown parser using negative-search flags
/// and bounded delimiter lookahead to prevent quadratic backtracking DoS.
pub fn parse_inline(text: &str) -> Vec<MdSpan> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    let mut no_more_backtick = false;
    let mut no_more_bold = false;
    let mut no_more_strike = false;
    let mut no_more_italic = false;
    let mut no_more_link = false;

    let flush = |buf: &mut String, spans: &mut Vec<MdSpan>| {
        if !buf.is_empty() {
            spans.push(MdSpan::Text(std::mem::take(buf)));
        }
    };

    while i < bytes.len() {
        // Inline code: `...`
        if bytes[i] == b'`' && !no_more_backtick {
            let tail = bounded_tail(text, i + 1);
            if let Some(end_rel) = tail.find('`') {
                flush(&mut buf, &mut spans);
                spans.push(MdSpan::Code(tail[..end_rel].to_string()));
                i += end_rel + 2;
                continue;
            } else if i + 1 + tail.len() == text.len() {
                no_more_backtick = true;
            }
        }
        // Bold: **...**
        if !no_more_bold && text[i..].starts_with("**") {
            let tail = bounded_tail(text, i + 2);
            if let Some(end_rel) = tail.find("**") {
                if end_rel > 0 {
                    flush(&mut buf, &mut spans);
                    spans.push(MdSpan::Bold(tail[..end_rel].to_string()));
                    i += end_rel + 4;
                    continue;
                }
            } else if i + 2 + tail.len() == text.len() {
                no_more_bold = true;
            }
        }
        // Strikethrough: ~~...~~
        if !no_more_strike && text[i..].starts_with("~~") {
            let tail = bounded_tail(text, i + 2);
            if let Some(end_rel) = tail.find("~~") {
                if end_rel > 0 {
                    flush(&mut buf, &mut spans);
                    spans.push(MdSpan::Strike(tail[..end_rel].to_string()));
                    i += end_rel + 4;
                    continue;
                }
            } else if i + 2 + tail.len() == text.len() {
                no_more_strike = true;
            }
        }
        // Italic: *...*
        if !no_more_italic && bytes[i] == b'*' && !text[i..].starts_with("**") {
            let tail = bounded_tail(text, i + 1);
            if let Some(end_rel) = tail.find('*') {
                if end_rel > 0 {
                    flush(&mut buf, &mut spans);
                    spans.push(MdSpan::Italic(tail[..end_rel].to_string()));
                    i += end_rel + 2;
                    continue;
                }
            } else if i + 1 + tail.len() == text.len() {
                no_more_italic = true;
            }
        }
        // Link: [label](url) — reject nested brackets inside label
        if !no_more_link && bytes[i] == b'[' {
            let tail = bounded_tail(text, i + 1);
            if let Some(mid) = tail.find("](") {
                let label = &tail[..mid];
                if !label.is_empty() && !label.contains('[') && !label.contains(']') {
                    let after_mid = &tail[mid + 2..];
                    if let Some(close) = after_mid.find(')') {
                        let url = &after_mid[..close];
                        if !url.is_empty() {
                            flush(&mut buf, &mut spans);
                            spans.push(MdSpan::Link {
                                label: label.to_string(),
                                url: url.to_string(),
                            });
                            i += mid + close + 4;
                            continue;
                        }
                    }
                }
            } else if i + 1 + tail.len() == text.len() {
                no_more_link = true;
            }
        }
        // Inline tag: #tag
        if bytes[i] == b'#'
            && (i == 0 || bytes[i - 1].is_ascii_whitespace())
            && i + 1 < bytes.len()
            && bytes[i + 1].is_ascii_alphabetic()
        {
            let mut end = i + 1;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric()
                    || bytes[end] == b'-'
                    || bytes[end] == b'_')
            {
                end += 1;
            }
            flush(&mut buf, &mut spans);
            spans.push(MdSpan::Tag(text[i..end].to_string()));
            i = end;
            continue;
        }

        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        buf.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut buf, &mut spans);
    spans
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch != '\n' && ch != '\t' && is_unsafe_display_char(ch) {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Returns `true` only for safe external link URLs (`http://`, `https://`, `mailto:`)
/// free of control/whitespace/BiDi/shell-unsafe characters and bounded to 2048 bytes.
pub fn is_safe_link_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return false;
    }
    if trimmed.chars().any(|c| {
        is_unsafe_display_char(c)
            || c.is_control()
            || c.is_whitespace()
            || matches!(
                c,
                '`' | '$' | '|' | ';' | '<' | '>' | '"' | '\'' | '\\' | '{' | '}'
            )
    }) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    {
        return !rest.is_empty() && !rest.starts_with('/') && !rest.starts_with('.');
    }
    if let Some(rest) = lower.strip_prefix("mailto:") {
        if let Some((local, domain)) = rest.split_once('@') {
            return !local.is_empty()
                && !local.starts_with('-')
                && !domain.is_empty()
                && domain.contains('.');
        }
        return false;
    }
    false
}

fn is_safe_html_url(url: &str) -> bool {
    is_safe_link_url(url)
}

fn sanitize_lang_class(lang: &str) -> String {
    lang.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'))
        .take(24)
        .collect()
}

fn render_spans_html(spans: &[MdSpan]) -> String {
    let mut out = String::new();
    for sp in spans {
        match sp {
            MdSpan::Text(t) => out.push_str(&escape_html(t)),
            MdSpan::Bold(t) => {
                out.push_str("<strong>");
                out.push_str(&escape_html(t));
                out.push_str("</strong>");
            }
            MdSpan::Italic(t) => {
                out.push_str("<em>");
                out.push_str(&escape_html(t));
                out.push_str("</em>");
            }
            MdSpan::Code(t) => {
                out.push_str("<code>");
                out.push_str(&escape_html(t));
                out.push_str("</code>");
            }
            MdSpan::Strike(t) => {
                out.push_str("<del>");
                out.push_str(&escape_html(t));
                out.push_str("</del>");
            }
            MdSpan::Tag(t) => {
                out.push_str("<span class=\"tag\">");
                out.push_str(&escape_html(t));
                out.push_str("</span>");
            }
            MdSpan::Link { label, url } => {
                if is_safe_html_url(url) {
                    out.push_str("<a href=\"");
                    out.push_str(&escape_html(url.trim()));
                    out.push_str("\" rel=\"noopener noreferrer\">");
                    out.push_str(&escape_html(label));
                    out.push_str("</a>");
                } else {
                    out.push_str(&escape_html(label));
                }
            }
        }
    }
    out
}

/// Extract clean plain text for a single Preview Markdown block (used for
/// Preview block selection, `Alt+C`, and right-click context menu Copy).
pub fn block_plain_text(blk: &MdBlock) -> String {
    let join_spans = |spans: &[MdSpan]| -> String {
        let mut s = String::new();
        for sp in spans {
            match sp {
                MdSpan::Text(t)
                | MdSpan::Bold(t)
                | MdSpan::Italic(t)
                | MdSpan::Code(t)
                | MdSpan::Strike(t)
                | MdSpan::Tag(t) => s.push_str(t),
                MdSpan::Link { label, url } => {
                    s.push_str(label);
                    if is_safe_html_url(url) {
                        s.push_str(" (");
                        s.push_str(url.trim());
                        s.push(')');
                    }
                }
            }
        }
        s
    };
    match blk {
        MdBlock::Heading { spans, .. }
        | MdBlock::Paragraph(spans)
        | MdBlock::BulletItem(spans)
        | MdBlock::Quote(spans) => join_spans(spans),
        MdBlock::Checklist { checked, spans, .. } => {
            let mark = if *checked { "[x] " } else { "[ ] " };
            format!("{mark}{}", join_spans(spans))
        }
        MdBlock::OrderedItem { number, spans } => {
            format!("{number}. {}", join_spans(spans))
        }
        MdBlock::CodeBlock { code, .. } => code.clone(),
        MdBlock::Rule => "---".to_string(),
    }
}

/// Export Markdown note to a clean, XSS-safe standalone HTML5 document with CSP.
pub fn render_markdown_to_html(title: &str, content: &str) -> String {
    let blocks = parse_markdown(content);
    let mut body = String::new();
    let mut i = 0;
    while i < blocks.len() {
        match &blocks[i] {
            MdBlock::Heading { level, spans } => {
                let lvl = (*level).clamp(1, 6);
                body.push_str(&format!("<h{lvl}>{}</h{lvl}>\n", render_spans_html(spans)));
            }
            MdBlock::Paragraph(spans) => {
                body.push_str(&format!("<p>{}</p>\n", render_spans_html(spans)));
            }
            MdBlock::Checklist { checked, spans, .. } => {
                let mark = if *checked { "checked" } else { "" };
                body.push_str(&format!(
                    "<p class=\"check\"><input type=\"checkbox\" disabled {mark}> {}</p>\n",
                    render_spans_html(spans)
                ));
            }
            MdBlock::BulletItem(_) => {
                body.push_str("<ul>\n");
                while let Some(MdBlock::BulletItem(spans)) = blocks.get(i) {
                    body.push_str(&format!("<li>{}</li>\n", render_spans_html(spans)));
                    i += 1;
                }
                body.push_str("</ul>\n");
                continue;
            }
            MdBlock::OrderedItem { .. } => {
                body.push_str("<ol>\n");
                while let Some(MdBlock::OrderedItem { spans, .. }) = blocks.get(i) {
                    body.push_str(&format!("<li>{}</li>\n", render_spans_html(spans)));
                    i += 1;
                }
                body.push_str("</ol>\n");
                continue;
            }
            MdBlock::Quote(spans) => {
                body.push_str(&format!(
                    "<blockquote>{}</blockquote>\n",
                    render_spans_html(spans)
                ));
            }
            MdBlock::CodeBlock { lang, code } => {
                body.push_str(&format!(
                    "<pre><code class=\"lang-{}\">{}</code></pre>\n",
                    sanitize_lang_class(lang),
                    escape_html(code)
                ));
            }
            MdBlock::Rule => body.push_str("<hr>\n"),
        }
        i += 1;
    }
    let clean_title = sanitize_display_text(title);
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none';\">\n\
         <title>{}</title>\n\
         <style>body{{font-family:system-ui,sans-serif;max-width:740px;margin:2rem auto;padding:0 1rem;line-height:1.6;color:#1c1e21}}\
         code{{background:#f0f2f5;padding:2px 5px;border-radius:4px}}pre{{background:#1e2028;color:#eceff4;padding:12px;border-radius:8px;overflow:auto}}\
         pre code{{background:none;padding:0}}blockquote{{border-left:3px solid #d98218;margin:0;padding:4px 12px;color:#555}}\
         .tag{{color:#2f7cf6;font-weight:600}}</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        escape_html(&clean_title)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_checklists_code_blocks_and_toggles_checkbox() {
        let md = "# Title\n\n- [ ] First task #todo\n- [x] Done\n\n```rust\nfn main() {}\n```\n";
        let blocks = parse_markdown(md);
        assert!(matches!(blocks[0], MdBlock::Heading { level: 1, .. }));
        assert!(matches!(
            blocks[1],
            MdBlock::Checklist {
                line_idx: 2,
                checked: false,
                ..
            }
        ));
        assert!(matches!(
            blocks[2],
            MdBlock::Checklist {
                line_idx: 3,
                checked: true,
                ..
            }
        ));
        assert!(matches!(blocks[3], MdBlock::CodeBlock { .. }));

        let toggled = toggle_checklist_line(md, 2).unwrap();
        assert!(toggled.contains("- [x] First task #todo"));
        let untoggled = toggle_checklist_line(&toggled, 3).unwrap();
        assert!(untoggled.contains("- [ ] Done"));
    }

    #[test]
    fn html_export_escapes_scripts_and_blocks_javascript_urls() {
        let evil = "# <script>alert(1)</script>\n\n[click](javascript:alert(1)) [ok]( https://renkuos.org )\n```rust tag\nfn a(){}\n```";
        let html = render_markdown_to_html("<bad>", evil);
        assert!(!html.contains("<script>"));
        assert!(!html.contains("javascript:"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("href=\"https://renkuos.org\" rel=\"noopener noreferrer\""));
        assert!(html.contains("Content-Security-Policy"));
        assert!(html.contains("class=\"lang-rusttag\""));
    }

    #[test]
    fn linear_time_on_adversarial_delimiters_and_nested_brackets() {
        let evil = "[".repeat(128 * 1024);
        let spans = parse_inline(&evil);
        assert_eq!(spans.len(), 1);

        let mixed = parse_inline("[foo] bar [baz](https://renkuos.org)");
        assert!(mixed.iter().any(|s| matches!(
            s,
            MdSpan::Link { label, url } if label == "baz" && url == "https://renkuos.org"
        )));
    }

    #[test]
    fn toggle_checklist_preserves_crlf_and_trailing_blank_lines() {
        let crlf = "# Title\r\n- [ ] One\r\n* [x] Two\r\n\r\n";
        let t1 = toggle_checklist_line(crlf, 1).unwrap();
        assert_eq!(t1, "# Title\r\n- [x] One\r\n* [x] Two\r\n\r\n");
        let t2 = toggle_checklist_line(&t1, 2).unwrap();
        assert_eq!(t2, "# Title\r\n- [x] One\r\n* [ ] Two\r\n\r\n");
        assert!(toggle_checklist_line(crlf, 99).is_none());

        let blocks = parse_markdown(
            "# Heading\n\nHello **world** `code` [safe](https://renkuos.org) [bad](javascript:evil)\n\n- [x] Done\n",
        );
        assert_eq!(block_plain_text(&blocks[0]), "Heading");
        assert_eq!(
            block_plain_text(&blocks[1]),
            "Hello world code safe (https://renkuos.org) bad"
        );
        assert_eq!(block_plain_text(&blocks[2]), "[x] Done");
    }

    #[test]
    fn safe_link_url_accepts_http_https_mailto_and_rejects_unsafe_schemes_or_shell_chars() {
        assert!(is_safe_link_url("https://renkuos.org"));
        assert!(is_safe_link_url("http://example.com/path?a=1&b=2#sec"));
        assert!(is_safe_link_url("mailto:hello@renkuos.org"));
        assert!(is_safe_link_url("  https://en.wikipedia.org/wiki/Haiku_(OS)  "));

        assert!(!is_safe_link_url(""));
        assert!(!is_safe_link_url("https://"));
        assert!(!is_safe_link_url("javascript:alert(1)"));
        assert!(!is_safe_link_url("file:///etc/passwd"));
        assert!(!is_safe_link_url("data:text/html,<script>alert(1)</script>"));
        assert!(!is_safe_link_url("https://evil.com/`id`"));
        assert!(!is_safe_link_url("https://evil.com/$(whoami)"));
        assert!(!is_safe_link_url("https://evil.com;rm -rf /"));
        assert!(!is_safe_link_url("https://evil.com|cat"));
        assert!(!is_safe_link_url("https://evil.com/a b"));
        assert!(!is_safe_link_url("mailto:-evil@example.com"));
        assert!(!is_safe_link_url("mailto:notanemail"));
    }
}
