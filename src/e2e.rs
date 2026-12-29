// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

//! Deterministic E2E action script parser and safe marker writer for `--e2e-actions`.

use crate::storage::{open_regular_nofollow, write_file_atomic};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Maximum size of an `--e2e-actions` script file (16 KiB).
pub const MAX_E2E_SCRIPT_BYTES: usize = 16 * 1024;

/// Strictly opt-in E2E action step parsed from `--e2e-actions <PATH>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum E2eAction {
    SleepMs(u64),
    Cmd(String),
    TypeText(String),
    Key(String),
    Marker(String),
    Quit,
}

/// Parses an E2E action script line-by-line (`sleep`, `cmd`, `type`, `key`, `marker`, `quit`).
pub fn parse_e2e_actions(script: &str) -> Vec<E2eAction> {
    let mut out = Vec::new();
    for line in script.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (verb, rest) = match trimmed.split_once(char::is_whitespace) {
            Some((v, r)) => (v, r.trim()),
            None => (trimmed, ""),
        };
        match verb {
            "sleep" => {
                if let Ok(ms) = rest.parse::<u64>() {
                    out.push(E2eAction::SleepMs(ms.clamp(10, 10_000)));
                }
            }
            "cmd" if !rest.is_empty() => out.push(E2eAction::Cmd(rest.to_string())),
            "type" if !rest.is_empty() => out.push(E2eAction::TypeText(rest.to_string())),
            "key" if !rest.is_empty() => out.push(E2eAction::Key(rest.to_ascii_lowercase())),
            "marker" if !rest.is_empty() => out.push(E2eAction::Marker(rest.to_string())),
            "quit" => out.push(E2eAction::Quit),
            _ => {}
        }
    }
    out
}

/// Reads and parses a regular (non-symlink) E2E action script bounded to [`MAX_E2E_SCRIPT_BYTES`].
pub fn read_e2e_actions_bounded(path: &Path) -> Result<Vec<E2eAction>, String> {
    let (file, _) = open_regular_nofollow(path)?;
    let mut buf = Vec::new();
    file.take((MAX_E2E_SCRIPT_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read E2E actions: {e}"))?;
    if buf.len() > MAX_E2E_SCRIPT_BYTES {
        return Err("E2E actions script exceeds 16 KiB limit".to_string());
    }
    let text = String::from_utf8(buf).map_err(|_| "E2E actions script is not valid UTF-8".to_string())?;
    Ok(parse_e2e_actions(&text))
}

/// Writes an E2E marker file strictly inside a canonicalized `/tmp` or `/boot/system/cache/tmp`
/// directory without allowing parent-directory traversal.
pub fn write_e2e_marker(path: &str, content: &str) {
    let p = PathBuf::from(path);
    if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
        return;
    }
    let Some(parent) = p.parent() else {
        return;
    };
    let Ok(canon_parent) = std::fs::canonicalize(parent) else {
        return;
    };
    let allowed_roots: Vec<PathBuf> = ["/tmp", "/boot/system/cache/tmp"]
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect();
    if allowed_roots.iter().any(|r| canon_parent.starts_with(r)) {
        let _ = write_file_atomic(&p, content.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_e2e_verbs_and_bounds_sleep() {
        let script = "\
# comment
sleep 5
sleep 99999
cmd new-folder
type Work Notes
key enter
marker /tmp/test_marker.txt
quit
";
        let steps = parse_e2e_actions(script);
        assert_eq!(
            steps,
            vec![
                E2eAction::SleepMs(10),
                E2eAction::SleepMs(10_000),
                E2eAction::Cmd("new-folder".to_string()),
                E2eAction::TypeText("Work Notes".to_string()),
                E2eAction::Key("enter".to_string()),
                E2eAction::Marker("/tmp/test_marker.txt".to_string()),
                E2eAction::Quit,
            ]
        );
    }

    #[test]
    fn bounded_reader_rejects_oversized_and_marker_rejects_escape() {
        let tmp = std::env::temp_dir().join(format!("renku_notes_e2e_mod_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let ok_file = tmp.join("ok.actions");
        std::fs::write(&ok_file, "cmd new-note\nquit\n").unwrap();
        let steps = read_e2e_actions_bounded(&ok_file).unwrap();
        assert_eq!(steps.len(), 2);

        let big_file = tmp.join("big.actions");
        std::fs::write(&big_file, vec![b'a'; MAX_E2E_SCRIPT_BYTES + 10]).unwrap();
        assert!(read_e2e_actions_bounded(&big_file).is_err());

        let m = tmp.join("marker.txt");
        write_e2e_marker(m.to_str().unwrap(), "ok=1\n");
        assert_eq!(std::fs::read_to_string(&m).unwrap(), "ok=1\n");

        // ParentDir traversal must be ignored
        write_e2e_marker("/tmp/../tmp/evil_marker.txt", "bad");
        assert!(!Path::new("/tmp/evil_marker.txt").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
