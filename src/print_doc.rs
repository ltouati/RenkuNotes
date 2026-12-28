// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use crate::markdown::{MdBlock, MdSpan, parse_markdown};

pub const MAX_PRINT_PAGES: usize = 50;

#[derive(Debug, Clone)]
pub struct PrintablePage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
struct PrintLine {
    text: String,
    accent: Option<u32>,
    shaded: bool,
    bold_heading: bool,
}

#[derive(Debug, Clone)]
pub struct PrintDocument {
    title: String,
    width: u32,
    height: u32,
    cols: usize,
    rows_per_page: usize,
    lines: Vec<PrintLine>,
    total_pages: usize,
}

impl PrintDocument {
    pub fn build(title: &str, markdown: &str, page_w_pt: f32, page_h_pt: f32) -> Self {
        let (width, height) = page_pixel_size(page_w_pt, page_h_pt);
        let (cols, rows_per_page) = page_grid(width, height);
        let max_lines = MAX_PRINT_PAGES.saturating_mul(rows_per_page);
        let lines = build_markdown_print_lines(markdown, cols, max_lines);
        let total_pages = if lines.is_empty() {
            1
        } else {
            lines.len().div_ceil(rows_per_page).min(MAX_PRINT_PAGES)
        };
        Self {
            title: normalize_ascii(title),
            width,
            height,
            cols,
            rows_per_page,
            lines,
            total_pages,
        }
    }

    pub fn total_pages(&self) -> usize {
        self.total_pages
    }

    pub fn render_page(&self, page_num: usize) -> PrintablePage {
        let page_num = page_num.clamp(1, self.total_pages.max(1));
        let mut rgba = vec![255u8; (self.width as usize) * (self.height as usize) * 4];
        let mut canvas = Canvas {
            rgba: &mut rgba,
            w: self.width,
            h: self.height,
        };
        let margin_x = 48u32;
        let header_y = 40u32;
        let body_y = 92u32;
        let line_h = 22u32;

        let header_right = format!("Page {page_num} / {}", self.total_pages);
        let max_left = self.cols.saturating_sub(header_right.len() + 2).max(8);
        let header_left = truncate_ascii(&format!("Notes - {}", self.title), max_left);
        canvas.draw_string(margin_x, header_y, &header_left, 2, 0x1C1E21);
        let right_x = self
            .width
            .saturating_sub(margin_x + (header_right.len() as u32) * 16);
        canvas.draw_string(right_x, header_y, &header_right, 2, 0x5E6570);
        canvas.fill_rect(
            margin_x,
            header_y + 26,
            self.width.saturating_sub(margin_x * 2),
            2,
            0xD8DCE4,
        );

        let start = page_num
            .saturating_sub(1)
            .saturating_mul(self.rows_per_page);
        if start < self.lines.len() {
            for (row, pl) in self.lines[start..]
                .iter()
                .take(self.rows_per_page)
                .enumerate()
            {
                let y = body_y + (row as u32) * line_h;
                if pl.shaded {
                    canvas.fill_rect(
                        margin_x - 6,
                        y.saturating_sub(2),
                        self.width.saturating_sub(margin_x * 2 - 12),
                        line_h,
                        0xF2F4F8,
                    );
                }
                if let Some(col) = pl.accent {
                    canvas.fill_rect(margin_x - 10, y + 2, 4, 14, col);
                }
                let fg = if pl.bold_heading { 0x111317 } else { 0x22252A };
                canvas.draw_string(margin_x, y, &pl.text, 2, fg);
                if pl.bold_heading {
                    canvas.draw_string(margin_x + 1, y, &pl.text, 2, fg);
                }
            }
        }

        PrintablePage {
            width: self.width,
            height: self.height,
            rgba,
        }
    }
}

fn spans_to_plain(spans: &[MdSpan]) -> String {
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
                s.push_str(" (");
                s.push_str(url);
                s.push(')');
            }
        }
    }
    normalize_ascii(&s)
}

fn build_markdown_print_lines(markdown: &str, cols: usize, max_lines: usize) -> Vec<PrintLine> {
    let cols = cols.max(32);
    let blocks = parse_markdown(markdown);
    let mut out = Vec::new();

    for blk in blocks {
        if out.len() >= max_lines {
            break;
        }
        match blk {
            MdBlock::Heading { spans, .. } => {
                for chunk in wrap_ascii(&spans_to_plain(&spans), cols) {
                    if out.len() >= max_lines {
                        break;
                    }
                    out.push(PrintLine {
                        text: chunk,
                        accent: Some(0xD98218),
                        shaded: false,
                        bold_heading: true,
                    });
                }
            }
            MdBlock::Paragraph(spans) => {
                for chunk in wrap_ascii(&spans_to_plain(&spans), cols) {
                    if out.len() >= max_lines {
                        break;
                    }
                    out.push(PrintLine {
                        text: chunk,
                        accent: None,
                        shaded: false,
                        bold_heading: false,
                    });
                }
            }
            MdBlock::Checklist { checked, spans, .. } => {
                let mark = if checked { "[x] " } else { "[ ] " };
                let text = format!("{mark}{}", spans_to_plain(&spans));
                for chunk in wrap_ascii(&text, cols) {
                    if out.len() >= max_lines {
                        break;
                    }
                    out.push(PrintLine {
                        text: chunk,
                        accent: Some(if checked { 0x2E9E5B } else { 0xD98218 }),
                        shaded: false,
                        bold_heading: false,
                    });
                }
            }
            MdBlock::BulletItem(spans) => {
                let text = format!("* {}", spans_to_plain(&spans));
                for chunk in wrap_ascii(&text, cols) {
                    if out.len() >= max_lines {
                        break;
                    }
                    out.push(PrintLine {
                        text: chunk,
                        accent: None,
                        shaded: false,
                        bold_heading: false,
                    });
                }
            }
            MdBlock::OrderedItem { number, spans } => {
                let text = format!("{number}. {}", spans_to_plain(&spans));
                for chunk in wrap_ascii(&text, cols) {
                    if out.len() >= max_lines {
                        break;
                    }
                    out.push(PrintLine {
                        text: chunk,
                        accent: None,
                        shaded: false,
                        bold_heading: false,
                    });
                }
            }
            MdBlock::Quote(spans) => {
                for chunk in wrap_ascii(&spans_to_plain(&spans), cols.saturating_sub(2)) {
                    if out.len() >= max_lines {
                        break;
                    }
                    out.push(PrintLine {
                        text: format!("  {chunk}"),
                        accent: Some(0xD98218),
                        shaded: false,
                        bold_heading: false,
                    });
                }
            }
            MdBlock::CodeBlock { code, .. } => {
                for line in code.lines() {
                    if out.len() >= max_lines {
                        break;
                    }
                    for chunk in wrap_ascii(&normalize_ascii(line), cols.saturating_sub(2)) {
                        if out.len() >= max_lines {
                            break;
                        }
                        out.push(PrintLine {
                            text: format!("  {chunk}"),
                            accent: Some(0x2F7CF6),
                            shaded: true,
                            bold_heading: false,
                        });
                    }
                }
            }
            MdBlock::Rule => {
                out.push(PrintLine {
                    text: "-".repeat(cols.min(48)),
                    accent: None,
                    shaded: false,
                    bold_heading: false,
                });
            }
        }
        // Blank spacer line between blocks
        if out.len() < max_lines {
            out.push(PrintLine {
                text: String::new(),
                accent: None,
                shaded: false,
                bold_heading: false,
            });
        }
    }
    out
}

fn wrap_ascii(text: &str, max_cols: usize) -> Vec<String> {
    let max_cols = max_cols.max(12);
    if text.is_empty() {
        return vec![String::new()];
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < chars.len() {
        let end = (idx + max_cols).min(chars.len());
        out.push(chars[idx..end].iter().collect());
        idx = end;
    }
    out
}

fn truncate_ascii(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars || max_chars < 4 {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

fn normalize_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\u{2014}' | '\u{2013}' | '\u{2212}' => out.push('-'),
            '\u{2026}' => out.push_str("..."),
            '\u{2022}' => out.push('*'),
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201C}' | '\u{201D}' | '\u{00AB}' | '\u{00BB}' => out.push('"'),
            '\u{00A0}' => out.push(' '),
            'é' | 'è' | 'ê' | 'ë' => out.push('e'),
            'É' | 'È' | 'Ê' | 'Ë' => out.push('E'),
            'à' | 'â' | 'ä' | 'á' => out.push('a'),
            'À' | 'Â' | 'Ä' | 'Á' => out.push('A'),
            'ô' | 'ö' | 'ó' => out.push('o'),
            'Ô' | 'Ö' | 'Ó' => out.push('O'),
            'ù' | 'û' | 'ü' | 'ú' => out.push('u'),
            'Ù' | 'Û' | 'Ü' | 'Ú' => out.push('U'),
            'î' | 'ï' | 'í' => out.push('i'),
            'Î' | 'Ï' | 'Í' => out.push('I'),
            'ç' => out.push('c'),
            'Ç' => out.push('C'),
            'ñ' => out.push('n'),
            'Ñ' => out.push('N'),
            'ß' => out.push_str("ss"),
            c if c.is_ascii() && (0x20..=0x7E).contains(&(c as u8)) => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

fn page_pixel_size(page_w_pt: f32, page_h_pt: f32) -> (u32, u32) {
    let w_pt = if page_w_pt.is_finite() && page_w_pt > 72.0 {
        page_w_pt
    } else {
        576.0
    };
    let h_pt = if page_h_pt.is_finite() && page_h_pt > 72.0 {
        page_h_pt
    } else {
        756.0
    };
    let scale = 150.0 / 72.0;
    let w = (w_pt * scale).round().clamp(600.0, 2000.0) as u32;
    let h = (h_pt * scale).round().clamp(600.0, 2400.0) as u32;
    (w, h)
}

fn page_grid(width: u32, height: u32) -> (usize, usize) {
    let usable_w = width.saturating_sub(96);
    let usable_h = height.saturating_sub(136);
    let cols = ((usable_w / 16) as usize).max(32);
    let rows = ((usable_h / 22) as usize).max(10);
    (cols, rows)
}

struct Canvas<'a> {
    rgba: &'a mut [u8],
    w: u32,
    h: u32,
}

impl Canvas<'_> {
    fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, rgb: u32) {
        let r = ((rgb >> 16) & 0xFF) as u8;
        let g = ((rgb >> 8) & 0xFF) as u8;
        let b = (rgb & 0xFF) as u8;
        let x1 = x.saturating_add(w).min(self.w);
        let y1 = y.saturating_add(h).min(self.h);
        for py in y..y1 {
            for px in x..x1 {
                let off = ((py as usize) * (self.w as usize) + (px as usize)) * 4;
                if off + 3 < self.rgba.len() {
                    self.rgba[off] = r;
                    self.rgba[off + 1] = g;
                    self.rgba[off + 2] = b;
                    self.rgba[off + 3] = 255;
                }
            }
        }
    }

    fn draw_string(&mut self, x: u32, y: u32, text: &str, scale: u32, rgb: u32) {
        let adv = 8 * scale;
        let mut cx = x;
        for ch in text.chars() {
            if cx + adv > self.w {
                break;
            }
            let glyph = glyph_8x8(ch);
            for (row, &bits) in glyph.iter().enumerate() {
                if bits == 0 {
                    continue;
                }
                for col in 0..8u32 {
                    if (bits & (1 << col)) != 0 {
                        self.fill_rect(
                            cx + col * scale,
                            y + (row as u32) * scale,
                            scale,
                            scale,
                            rgb,
                        );
                    }
                }
            }
            cx = cx.saturating_add(adv);
        }
    }
}

fn glyph_8x8(ch: char) -> [u8; 8] {
    let c = if ch.is_ascii() { ch as u8 } else { b'?' };
    if !(0x20..=0x7E).contains(&c) {
        return [0x00, 0x3C, 0x42, 0x20, 0x18, 0x00, 0x18, 0x00];
    }
    FONT8X8_BASIC[(c - 0x20) as usize]
}

const FONT8X8_BASIC: [[u8; 8]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x18, 0x3C, 0x3C, 0x18, 0x18, 0x00, 0x18, 0x00],
    [0x36, 0x36, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x36, 0x36, 0x7F, 0x36, 0x7F, 0x36, 0x36, 0x00],
    [0x0C, 0x3E, 0x03, 0x1E, 0x30, 0x1F, 0x0C, 0x00],
    [0x00, 0x63, 0x33, 0x18, 0x0C, 0x66, 0x63, 0x00],
    [0x1C, 0x36, 0x1C, 0x6E, 0x3B, 0x33, 0x6E, 0x00],
    [0x06, 0x06, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x18, 0x0C, 0x06, 0x06, 0x06, 0x0C, 0x18, 0x00],
    [0x06, 0x0C, 0x18, 0x18, 0x18, 0x0C, 0x06, 0x00],
    [0x00, 0x66, 0x3C, 0xFF, 0x3C, 0x66, 0x00, 0x00],
    [0x00, 0x0C, 0x0C, 0x3F, 0x0C, 0x0C, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C, 0x06],
    [0x00, 0x00, 0x00, 0x3F, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C, 0x00],
    [0x60, 0x30, 0x18, 0x0C, 0x06, 0x03, 0x01, 0x00],
    [0x3E, 0x63, 0x73, 0x7B, 0x6F, 0x67, 0x3E, 0x00],
    [0x0C, 0x0E, 0x0C, 0x0C, 0x0C, 0x0C, 0x3F, 0x00],
    [0x1E, 0x33, 0x30, 0x1C, 0x06, 0x33, 0x3F, 0x00],
    [0x1E, 0x33, 0x30, 0x1C, 0x30, 0x33, 0x1E, 0x00],
    [0x38, 0x3C, 0x36, 0x33, 0x7F, 0x30, 0x78, 0x00],
    [0x3F, 0x03, 0x1F, 0x30, 0x30, 0x33, 0x1E, 0x00],
    [0x1C, 0x06, 0x03, 0x1F, 0x33, 0x33, 0x1E, 0x00],
    [0x3F, 0x33, 0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x00],
    [0x1E, 0x33, 0x33, 0x1E, 0x33, 0x33, 0x1E, 0x00],
    [0x1E, 0x33, 0x33, 0x3E, 0x30, 0x18, 0x0E, 0x00],
    [0x00, 0x0C, 0x0C, 0x00, 0x00, 0x0C, 0x0C, 0x00],
    [0x00, 0x0C, 0x0C, 0x00, 0x00, 0x0C, 0x0C, 0x06],
    [0x18, 0x0C, 0x06, 0x03, 0x06, 0x0C, 0x18, 0x00],
    [0x00, 0x00, 0x3F, 0x00, 0x00, 0x3F, 0x00, 0x00],
    [0x06, 0x0C, 0x18, 0x30, 0x18, 0x0C, 0x06, 0x00],
    [0x1E, 0x33, 0x30, 0x18, 0x0C, 0x00, 0x0C, 0x00],
    [0x3E, 0x63, 0x7B, 0x7B, 0x7B, 0x03, 0x1E, 0x00],
    [0x0C, 0x1E, 0x33, 0x33, 0x3F, 0x33, 0x33, 0x00],
    [0x3F, 0x66, 0x66, 0x3E, 0x66, 0x66, 0x3F, 0x00],
    [0x3C, 0x66, 0x03, 0x03, 0x03, 0x66, 0x3C, 0x00],
    [0x1F, 0x36, 0x66, 0x66, 0x66, 0x36, 0x1F, 0x00],
    [0x7F, 0x46, 0x16, 0x1E, 0x16, 0x46, 0x7F, 0x00],
    [0x7F, 0x46, 0x16, 0x1E, 0x16, 0x06, 0x0F, 0x00],
    [0x3C, 0x66, 0x03, 0x03, 0x73, 0x66, 0x7C, 0x00],
    [0x33, 0x33, 0x33, 0x3F, 0x33, 0x33, 0x33, 0x00],
    [0x1E, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x1E, 0x00],
    [0x78, 0x30, 0x30, 0x30, 0x33, 0x33, 0x1E, 0x00],
    [0x67, 0x66, 0x36, 0x1E, 0x36, 0x66, 0x67, 0x00],
    [0x0F, 0x06, 0x06, 0x06, 0x46, 0x66, 0x7F, 0x00],
    [0x63, 0x77, 0x7F, 0x7F, 0x6B, 0x63, 0x63, 0x00],
    [0x63, 0x67, 0x6F, 0x7B, 0x73, 0x63, 0x63, 0x00],
    [0x1C, 0x36, 0x63, 0x63, 0x63, 0x36, 0x1C, 0x00],
    [0x3F, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x0F, 0x00],
    [0x1E, 0x33, 0x33, 0x33, 0x3B, 0x1E, 0x38, 0x00],
    [0x3F, 0x66, 0x66, 0x3E, 0x36, 0x66, 0x67, 0x00],
    [0x1E, 0x33, 0x07, 0x0E, 0x38, 0x33, 0x1E, 0x00],
    [0x3F, 0x2D, 0x0C, 0x0C, 0x0C, 0x0C, 0x1E, 0x00],
    [0x33, 0x33, 0x33, 0x33, 0x33, 0x33, 0x3F, 0x00],
    [0x33, 0x33, 0x33, 0x33, 0x33, 0x1E, 0x0C, 0x00],
    [0x63, 0x63, 0x63, 0x6B, 0x7F, 0x77, 0x63, 0x00],
    [0x63, 0x63, 0x36, 0x1C, 0x1C, 0x36, 0x63, 0x00],
    [0x33, 0x33, 0x33, 0x1E, 0x0C, 0x0C, 0x1E, 0x00],
    [0x7F, 0x63, 0x31, 0x18, 0x4C, 0x66, 0x7F, 0x00],
    [0x1E, 0x06, 0x06, 0x06, 0x06, 0x06, 0x1E, 0x00],
    [0x03, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x40, 0x00],
    [0x1E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x1E, 0x00],
    [0x08, 0x1C, 0x36, 0x63, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF],
    [0x0C, 0x0C, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x1E, 0x30, 0x3E, 0x33, 0x6E, 0x00],
    [0x07, 0x06, 0x06, 0x3E, 0x66, 0x66, 0x3B, 0x00],
    [0x00, 0x00, 0x1E, 0x33, 0x03, 0x33, 0x1E, 0x00],
    [0x38, 0x30, 0x30, 0x3E, 0x33, 0x33, 0x6E, 0x00],
    [0x00, 0x00, 0x1E, 0x33, 0x3F, 0x03, 0x1E, 0x00],
    [0x1C, 0x36, 0x06, 0x0F, 0x06, 0x06, 0x0F, 0x00],
    [0x00, 0x00, 0x6E, 0x33, 0x33, 0x3E, 0x30, 0x1F],
    [0x07, 0x06, 0x36, 0x6E, 0x66, 0x66, 0x67, 0x00],
    [0x0C, 0x00, 0x0E, 0x0C, 0x0C, 0x0C, 0x1E, 0x00],
    [0x30, 0x00, 0x30, 0x30, 0x30, 0x33, 0x33, 0x1E],
    [0x07, 0x06, 0x66, 0x36, 0x1E, 0x36, 0x67, 0x00],
    [0x0E, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x1E, 0x00],
    [0x00, 0x00, 0x33, 0x7F, 0x7F, 0x6B, 0x63, 0x00],
    [0x00, 0x00, 0x1F, 0x33, 0x33, 0x33, 0x33, 0x00],
    [0x00, 0x00, 0x1E, 0x33, 0x33, 0x33, 0x1E, 0x00],
    [0x00, 0x00, 0x3B, 0x66, 0x66, 0x3E, 0x06, 0x0F],
    [0x00, 0x00, 0x6E, 0x33, 0x33, 0x3E, 0x30, 0x78],
    [0x00, 0x00, 0x3B, 0x6E, 0x66, 0x06, 0x0F, 0x00],
    [0x00, 0x00, 0x3E, 0x03, 0x1E, 0x30, 0x1F, 0x00],
    [0x08, 0x0C, 0x3E, 0x0C, 0x0C, 0x2C, 0x18, 0x00],
    [0x00, 0x00, 0x33, 0x33, 0x33, 0x33, 0x6E, 0x00],
    [0x00, 0x00, 0x33, 0x33, 0x33, 0x1E, 0x0C, 0x00],
    [0x00, 0x00, 0x63, 0x6B, 0x7F, 0x7F, 0x36, 0x00],
    [0x00, 0x00, 0x63, 0x36, 0x1C, 0x36, 0x63, 0x00],
    [0x00, 0x00, 0x33, 0x33, 0x33, 0x3E, 0x30, 0x1F],
    [0x00, 0x00, 0x3F, 0x19, 0x0C, 0x26, 0x3F, 0x00],
    [0x38, 0x0C, 0x0C, 0x07, 0x0C, 0x0C, 0x38, 0x00],
    [0x18, 0x18, 0x18, 0x00, 0x18, 0x18, 0x18, 0x00],
    [0x07, 0x0C, 0x0C, 0x38, 0x0C, 0x0C, 0x07, 0x00],
    [0x6E, 0x3B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_markdown_print_pages_with_bounds() {
        let md = "# Notes Plan\n\n- [ ] Task one\n- [x] Done\n\n```rust\nfn hi() {}\n```\n";
        let doc = PrintDocument::build("Notes Plan", md, 576.0, 756.0);
        assert_eq!(doc.total_pages(), 1);
        let page = doc.render_page(1);
        assert_eq!(page.rgba.len(), (page.width as usize) * (page.height as usize) * 4);
        let dark = page
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] < 100)
            .count();
        assert!(dark > 300);
    }
}
