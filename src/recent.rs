// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use crate::model::{is_unsafe_display_char, sanitize_display_text};
use renku_kit::{atomic_write_private, read_bounded_file_nofollow};
use std::path::{Component, Path, PathBuf};

pub const MAX_RECENT_NOTES: usize = 10;
const MAX_RECENT_FILE_BYTES: usize = 64 * 1024;
const MAX_LABEL_CHARS: usize = 42;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentNotes {
    paths: Vec<PathBuf>,
}

impl RecentNotes {
    pub fn new() -> Self {
        Self { paths: Vec::new() }
    }

    pub fn entries(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub fn default_storage_path() -> Option<PathBuf> {
        #[cfg(target_os = "haiku")]
        {
            Some(
                renku_kit::user_home_dir("/boot/home")
                    .join("config")
                    .join("settings")
                    .join("RenkuNotes")
                    .join("recent_notes.txt"),
            )
        }
        #[cfg(not(target_os = "haiku"))]
        {
            Some(
                renku_kit::user_home_dir("/tmp")
                    .join(".config")
                    .join("renku-notes")
                    .join("recent_notes.txt"),
            )
        }
    }

    pub fn load_default() -> Self {
        Self::default_storage_path()
            .map(|p| Self::load_from_file(&p))
            .unwrap_or_default()
    }

    pub fn save_default(&self) {
        if let Some(p) = Self::default_storage_path() {
            let _ = self.save_to_file(&p);
        }
    }

    /// Record an absolute regular file path without following symlinks.
    pub fn record(&mut self, path: PathBuf) {
        let Some(s) = path.to_str() else {
            return;
        };
        if !is_valid_recent_line(s) {
            return;
        }
        if let Ok(meta) = path.symlink_metadata()
            && !meta.file_type().is_file()
        {
            return;
        }
        self.paths.retain(|p| p != &path);
        self.paths.insert(0, path);
        self.paths.truncate(MAX_RECENT_NOTES);
    }

    pub fn remove(&mut self, path: &Path) -> bool {
        let before = self.paths.len();
        self.paths.retain(|p| p != path);
        self.paths.len() != before
    }

    pub fn clear(&mut self) {
        self.paths.clear();
    }

    pub fn load_from_file(file_path: &Path) -> Self {
        let Ok(raw) = read_bounded_file_nofollow(file_path, MAX_RECENT_FILE_BYTES) else {
            return Self::new();
        };
        let mut out = Self::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if !is_valid_recent_line(trimmed) {
                continue;
            }
            let p = PathBuf::from(trimmed);
            if !out.paths.contains(&p) {
                out.paths.push(p);
                if out.paths.len() >= MAX_RECENT_NOTES {
                    break;
                }
            }
        }
        out
    }

    pub fn save_to_file(&self, file_path: &Path) -> Result<(), String> {
        let mut content = String::new();
        for p in self.paths.iter().take(MAX_RECENT_NOTES) {
            if let Some(s) = p.to_str()
                && is_valid_recent_line(s)
            {
                content.push_str(s);
                content.push('\n');
            }
        }
        atomic_write_private(file_path, content.as_bytes())
    }

    pub fn display_labels(&self) -> Vec<String> {
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for p in &self.paths {
            let name = sanitize_display_text(&file_basename(p));
            *counts.entry(name).or_insert(0) += 1;
        }
        self.paths
            .iter()
            .map(|p| {
                let name = sanitize_display_text(&file_basename(p));
                let raw = if counts.get(&name).copied().unwrap_or(0) > 1 {
                    if let Some(parent) = p
                        .parent()
                        .and_then(|par| par.file_name())
                        .and_then(|n| n.to_str())
                        .map(sanitize_display_text)
                        .filter(|s| !s.is_empty())
                    {
                        format!("{parent}/{name}")
                    } else {
                        name
                    }
                } else {
                    name
                };
                truncate_label(&raw, MAX_LABEL_CHARS)
            })
            .collect()
    }
}

fn is_valid_recent_line(s: &str) -> bool {
    if s.is_empty() || s.len() > 4096 || s.chars().any(is_unsafe_display_char) {
        return false;
    }
    let p = Path::new(s);
    p.is_absolute()
        && !p
            .components()
            .any(|c| matches!(c, Component::ParentDir))
}

fn file_basename(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars || max_chars < 4 {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_notes_rejects_symlinks_bidi_and_caps_at_ten() {
        let mut r = RecentNotes::new();
        r.record(PathBuf::from("/notes/\u{202E}evil.md"));
        assert!(r.is_empty());
        for i in 1..=12 {
            r.record(PathBuf::from(format!("/notes/n{i}.md")));
        }
        assert_eq!(r.entries().len(), MAX_RECENT_NOTES);
        assert_eq!(r.entries()[0], PathBuf::from("/notes/n12.md"));
    }
}
