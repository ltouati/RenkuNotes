// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use crate::model::sanitize_display_text;
use renku_kit::{
    detect_system_locale, format_localized_single_pass, read_bounded_file_nofollow, user_home_dir,
};
use std::collections::HashMap;
use std::path::PathBuf;

pub const APP_SIGNATURE: &str = "application/x-vnd.RenkuOS-Notes";
const MAX_CATALOG_BYTES: usize = 256 * 1024;
const EMBEDDED_EN_CATKEYS: &str = include_str!("../data/catalogs/en.catkeys");
const EMBEDDED_FR_CATKEYS: &str = include_str!("../data/catalogs/fr.catkeys");
const EMBEDDED_DE_CATKEYS: &str = include_str!("../data/catalogs/de.catkeys");
const EMBEDDED_ES_CATKEYS: &str = include_str!("../data/catalogs/es.catkeys");
const EMBEDDED_JA_CATKEYS: &str = include_str!("../data/catalogs/ja.catkeys");

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    entries: HashMap<String, String>,
}

impl Catalog {
    pub fn load_for_locale(locale: Option<&str>) -> Self {
        let detected = detect_system_locale(locale);
        let lang = match detected.as_str() {
            "fr" | "de" | "es" | "ja" | "en" => detected.as_str(),
            _ => "en",
        };

        // Start from embedded English so internal keys always resolve, overlay the
        // embedded target locale, and finally overlay any installed disk catalog.
        let mut catalog = Self::parse(EMBEDDED_EN_CATKEYS);
        if let Some(embedded) = Self::embedded_for_lang(lang)
            && lang != "en"
        {
            catalog.overlay_raw(embedded);
        }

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
                catalog.overlay_raw(&raw);
                break;
            }
        }
        catalog
    }

    fn embedded_for_lang(lang: &str) -> Option<&'static str> {
        match lang {
            "en" => Some(EMBEDDED_EN_CATKEYS),
            "fr" => Some(EMBEDDED_FR_CATKEYS),
            "de" => Some(EMBEDDED_DE_CATKEYS),
            "es" => Some(EMBEDDED_ES_CATKEYS),
            "ja" => Some(EMBEDDED_JA_CATKEYS),
            _ => None,
        }
    }

    pub fn parse(content: &str) -> Self {
        let mut catalog = Self::default();
        catalog.overlay_raw(content);
        catalog
    }

    pub fn overlay_raw(&mut self, content: &str) {
        for line in content.lines().skip(1) {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() == 4 && !parts[3].is_empty() {
                let clean = sanitize_display_text(parts[3]);
                if !clean.is_empty() {
                    self.entries.insert(parts[0].to_string(), clean);
                }
            }
        }
    }

    pub fn tr<'a>(&'a self, key: &'a str) -> &'a str {
        self.entries.get(key).map(String::as_str).unwrap_or(key)
    }

    pub fn tr_fmt(&self, key: &str, pairs: &[(&str, &str)]) -> String {
        format_localized_single_pass(self.tr(key), pairs)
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

    #[test]
    fn embeds_all_five_locales_with_welcome_window_and_print_keys() {
        let expected = [
            ("en", "Notes", "New Note", "Welcome to Notes"),
            ("fr", "Notes", "Nouvelle note", "Bienvenue dans Notes"),
            ("de", "Notizen", "Neue Notiz", "Willkommen bei Notizen"),
            ("es", "Notas", "Nueva nota", "Bienvenido a Notas"),
            ("ja", "メモ", "新規メモ", "メモへようこそ"),
        ];
        for (lang, win_title, new_note, welcome_title) in expected {
            let cat = Catalog::load_for_locale(Some(lang));
            assert_eq!(cat.tr("Notes"), win_title, "window title for {lang}");
            assert_eq!(cat.tr("New Note"), new_note, "new note for {lang}");
            assert_eq!(cat.tr("WelcomeTitle"), welcome_title, "welcome title for {lang}");
            let intro = cat.tr("WelcomeIntro");
            assert_ne!(intro, "WelcomeIntro", "WelcomeIntro missing for {lang}");
            assert!(
                !intro.contains("BFS"),
                "WelcomeIntro must not contain BFS jargon for {lang}: {intro}"
            );
            for key in [
                "WelcomeChecklistHeading",
                "WelcomeCheck1",
                "WelcomeCheck2",
                "WelcomeCheck3",
                "WelcomeCheck4",
                "WelcomeCodeHeading",
                "WelcomeTip",
                "Selected start page {start} exceeds document length ({total})",
                "Invalid page range {first}–{last}",
            ] {
                assert_ne!(
                    cat.tr(key),
                    if lang == "en" { "__MISSING__" } else { key },
                    "key {key} should be translated for {lang}"
                );
            }
        }
    }

    #[test]
    fn format_single_pass_prevents_placeholder_injection() {
        let cat = Catalog::load_for_locale(Some("en"));
        let msg = cat.tr_fmt(
            "Selected start page {start} exceeds document length ({total})",
            &[("{start}", "{total}"), ("{total}", "3")],
        );
        assert_eq!(
            msg,
            "Selected start page {total} exceeds document length (3)"
        );
    }

    #[test]
    fn overlay_preserves_embedded_keys_while_applying_overrides() {
        let mut cat = Catalog::load_for_locale(Some("fr"));
        cat.overlay_raw(
            "1\tfr\tapplication/x-vnd.RenkuOS-Notes\t0\nNotes\tNotes\t\tMes Notes\n",
        );
        assert_eq!(cat.tr("Notes"), "Mes Notes");
        // Unoverridden keys remain intact from the embedded French catalog.
        assert_eq!(cat.tr("New Note"), "Nouvelle note");
        assert_eq!(cat.tr("WelcomeTitle"), "Bienvenue dans Notes");
    }
}
