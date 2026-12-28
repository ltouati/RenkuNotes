// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use crate::model::sanitize_display_text;
use renku_kit::{read_bounded_file_nofollow, safe_locale_code, user_home_dir};
use std::collections::HashMap;
use std::path::PathBuf;

pub const APP_SIGNATURE: &str = "application/x-vnd.RenkuOS-Notes";
const MAX_CATALOG_BYTES: usize = 256 * 1024;
const EMBEDDED_EN_CATKEYS: &str = include_str!("../data/catalogs/en.catkeys");

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    entries: HashMap<String, String>,
}

impl Catalog {
    pub fn load_for_locale(locale: Option<&str>) -> Self {
        let raw_locale = locale
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string)
            .or_else(|| std::env::var("LC_ALL").ok().filter(|s| !s.is_empty()))
            .or_else(|| std::env::var("LC_MESSAGES").ok().filter(|s| !s.is_empty()))
            .or_else(|| std::env::var("LANG").ok().filter(|s| !s.is_empty()));
        let lang = match raw_locale.as_deref().map(safe_locale_code) {
            Some(code) => match code.as_str() {
                "fr" | "de" | "es" | "ja" | "en" => code,
                _ => "en".to_string(),
            },
            None => "en".to_string(),
        };

        let home = user_home_dir("/boot/home");
        let candidates = [
            home.join(format!(
                "config/non-packaged/data/locale/catalogs/{APP_SIGNATURE}/{lang}.catkeys"
            )),
            home.join(format!(
                "config/data/locale/catalogs/{APP_SIGNATURE}/{lang}.catkeys"
            )),
            PathBuf::from(format!(
                "/boot/system/non-packaged/data/locale/catalogs/{APP_SIGNATURE}/{lang}.catkeys"
            )),
            PathBuf::from(format!(
                "/boot/system/data/locale/catalogs/{APP_SIGNATURE}/{lang}.catkeys"
            )),
        ];
        for path in &candidates {
            if let Ok(raw) = read_bounded_file_nofollow(path, MAX_CATALOG_BYTES) {
                return Self::parse(&raw);
            }
        }
        // Fallback to embedded English catalog so internal keys like "PinnedBadge" always resolve.
        Self::parse(EMBEDDED_EN_CATKEYS)
    }

    pub fn parse(content: &str) -> Self {
        let mut entries = HashMap::new();
        for line in content.lines().skip(1) {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() == 4 && !parts[3].is_empty() {
                let clean = sanitize_display_text(parts[3]);
                if !clean.is_empty() {
                    entries.insert(parts[0].to_string(), clean);
                }
            }
        }
        Self { entries }
    }

    pub fn tr<'a>(&'a self, key: &'a str) -> &'a str {
        self.entries.get(key).map(String::as_str).unwrap_or(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_catkeys_sanitizes_and_resolves_embedded_fallback() {
        let cat = Catalog::parse(
            "1\tfr\tapplication/x-vnd.RenkuOS-Notes\t0\nNew Note\tNotes\t\tNouvelle\u{202E} note\n",
        );
        assert_eq!(cat.tr("New Note"), "Nouvelle note");
        assert_eq!(cat.tr("Missing"), "Missing");

        let fallback = Catalog::load_for_locale(Some("en"));
        assert_eq!(fallback.tr("PinnedBadge"), "Pinned");
    }
}
