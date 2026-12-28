// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

use crate::editor::MAX_NOTE_BYTES;
use crate::markdown::render_markdown_to_html;
use crate::model::{
    NoteMeta, extract_inline_tags, extract_title_and_snippet, sanitize_display_text,
    sanitize_folder_name, slugify_filename,
};
use renku_kit::user_home_dir;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const TRASH_DIR_NAME: &str = ".Trash";
const META_FILE_NAME: &str = ".renku-notes-meta.json";
const MAX_VAULT_FOLDERS: usize = 64;
const MAX_VAULT_NOTES: usize = 2000;
const MAX_DIR_SCAN: usize = 2048;
const MAX_COLLISION_RETRIES: u32 = 1000;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const fn o_nofollow_flag() -> i32 {
    0x20000
}
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const fn o_nonblock_flag() -> i32 {
    0x800
}
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const fn o_nofollow_flag() -> i32 {
    0x10000
}
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const fn o_nonblock_flag() -> i32 {
    0x800
}
#[cfg(target_os = "haiku")]
const fn o_nofollow_flag() -> i32 {
    0x0008_0000
}
#[cfg(target_os = "haiku")]
const fn o_nonblock_flag() -> i32 {
    0x0000_0080
}
#[cfg(not(any(
    all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")),
    target_os = "haiku"
)))]
compile_error!("Unsupported Unix target: define O_NOFOLLOW and O_NONBLOCK");

pub fn is_regular_file_nofollow(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_file())
}

pub fn open_regular_nofollow(path: &Path) -> Result<(File, u64), String> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        opts.custom_flags(o_nofollow_flag() | o_nonblock_flag());
    }
    let file = opts
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("refusing non-regular file: {}", path.display()));
    }
    let mtime = meta.mtime().max(0) as u64;
    Ok((file, mtime))
}

pub fn read_note_with_mtime(path: &Path) -> Result<(String, u64), String> {
    let (file, mtime) = open_regular_nofollow(path)?;
    let mut raw = Vec::new();
    file.take((MAX_NOTE_BYTES as u64) + 1)
        .read_to_end(&mut raw)
        .map_err(|e| format!("read failed: {e}"))?;
    if raw.len() > MAX_NOTE_BYTES {
        return Err("note exceeds 2 MiB size limit".to_string());
    }
    Ok((String::from_utf8_lossy(&raw).into_owned(), mtime))
}

pub fn read_note_content(path: &Path) -> Result<String, String> {
    read_note_with_mtime(path).map(|(c, _)| c)
}

/// Atomically write a user-accessible file (`0600`, `O_CREAT | O_EXCL | O_NOFOLLOW`
/// temp file + `sync_all` + `rename`) **without** altering permissions on existing
/// user directories (such as `~/Notes`, `~/Desktop`, or `/tmp`).
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| "path has no parent directory".to_string())?;
    if parent.symlink_metadata().is_err() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
    }
    let parent_meta = parent
        .symlink_metadata()
        .map_err(|e| format!("stat parent failed: {e}"))?;
    if parent_meta.file_type().is_symlink() || !parent_meta.file_type().is_dir() {
        return Err("refusing symlink or non-directory parent".to_string());
    }
    if let Ok(dst_meta) = path.symlink_metadata()
        && (dst_meta.file_type().is_symlink() || !dst_meta.file_type().is_file())
    {
        return Err("refusing to overwrite symlink or non-regular file".to_string());
    }

    let pid = std::process::id();
    let mut created: Option<(PathBuf, File)> = None;
    for _ in 0..32 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".renku-notes-tmp-{pid}-{seq}.tmp"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true).mode(0o600);
        #[cfg(unix)]
        {
            opts.custom_flags(o_nofollow_flag());
        }
        match opts.open(&tmp) {
            Ok(f) => {
                created = Some((tmp, f));
                break;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("open temp file failed: {e}")),
        }
    }
    let (tmp_path, file) =
        created.ok_or_else(|| "could not allocate unique temp file".to_string())?;

    let write_res: Result<(), String> = (|| {
        let mut w = BufWriter::new(file);
        w.write_all(bytes)
            .map_err(|e| format!("write failed: {e}"))?;
        w.flush().map_err(|e| format!("flush failed: {e}"))?;
        let inner = w
            .into_inner()
            .map_err(|e| format!("flush failed: {e}"))?;
        inner.sync_all().map_err(|e| format!("sync failed: {e}"))?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("rename failed: {e}"));
    }
    Ok(())
}

/// Persisted lightweight metadata sidecar inside `~/Notes/.renku-notes-meta.json`
/// mirroring pinned status and original folder for trashed notes (so it works
/// identically on BFS and non-BFS filesystems, while Haiku BFS attributes are
/// also written via `addattr` for Spotlight & Tracker indexing).
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct VaultSidecar {
    #[serde(default)]
    pinned: BTreeSet<String>,
    /// Maps trashed filename -> original relative folder name for Restore.
    #[serde(default)]
    trash_origin: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct VaultSnapshot {
    pub notes: Vec<NoteMeta>,
    pub folders: Vec<String>,
    pub tags: Vec<(String, usize)>,
}

pub fn default_vault_dir() -> PathBuf {
    #[cfg(target_os = "haiku")]
    {
        user_home_dir("/boot/home").join("Notes")
    }
    #[cfg(not(target_os = "haiku"))]
    {
        user_home_dir("/tmp").join("Notes")
    }
}

fn create_dir_private(dir: &Path) -> Result<(), String> {
    let mut b = DirBuilder::new();
    b.recursive(true).mode(0o700);
    b.create(dir)
        .map_err(|e| format!("create directory failed: {e}"))
}

pub fn ensure_vault_initialized(vault_dir: &Path) -> Result<(), String> {
    if vault_dir.symlink_metadata().is_err() {
        create_dir_private(vault_dir)?;
    }
    let meta = vault_dir
        .symlink_metadata()
        .map_err(|e| format!("stat vault failed: {e}"))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err("refusing symlink or non-directory vault root".to_string());
    }
    Ok(())
}

/// Ensure `vault_dir/<single_component>` is a real, non-symlink directory (creating it
/// with `0700` if absent). Rejects path traversal, absolute components, symlinks, and files.
fn ensure_real_subdir(vault_dir: &Path, child_name: &str) -> Result<PathBuf, String> {
    ensure_vault_initialized(vault_dir)?;
    let mut comps = Path::new(child_name).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => return Err("invalid subdirectory name".to_string()),
    }
    let dir = vault_dir.join(child_name);
    match dir.symlink_metadata() {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(format!(
                    "refusing symlink or non-directory target: {}",
                    sanitize_display_text(child_name)
                ));
            }
            Ok(dir)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let mut b = DirBuilder::new();
            b.mode(0o700);
            b.create(&dir)
                .map_err(|err| format!("create folder failed: {err}"))?;
            Ok(dir)
        }
        Err(e) => Err(format!("stat folder failed: {e}")),
    }
}

fn verify_confined_regular_file(root: &Path, file_path: &Path) -> Result<(), String> {
    let rel = file_path
        .strip_prefix(root)
        .map_err(|_| "path is outside vault".to_string())?;
    if rel
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("invalid path component inside vault".to_string());
    }
    let meta = file_path
        .symlink_metadata()
        .map_err(|e| format!("cannot stat note: {e}"))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err("refusing symlink or non-regular note".to_string());
    }
    Ok(())
}

/// Strictly load the vault sidecar: returns `Ok(default)` only when absent (`NotFound`);
/// returns `Err` on corrupted JSON or I/O error so callers never silently wipe pins/trash origins.
fn load_sidecar_strict(vault_dir: &Path) -> Result<VaultSidecar, String> {
    let path = vault_dir.join(META_FILE_NAME);
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(VaultSidecar::default()),
        Err(e) => return Err(format!("cannot stat metadata sidecar: {e}")),
        Ok(m) if !m.file_type().is_file() => {
            return Err("refusing non-regular metadata sidecar".to_string());
        }
        Ok(_) => {}
    }
    let raw = read_note_content(&path)?;
    serde_json::from_str(&raw).map_err(|e| format!("corrupted metadata sidecar: {e}"))
}

fn save_sidecar(vault_dir: &Path, sidecar: &VaultSidecar) -> Result<(), String> {
    let path = vault_dir.join(META_FILE_NAME);
    let json = serde_json::to_vec_pretty(sidecar).map_err(|e| e.to_string())?;
    write_file_atomic(&path, &json)
}

fn rel_key(vault_dir: &Path, path: &Path) -> String {
    path.strip_prefix(vault_dir)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn is_markdown_file(path: &Path) -> bool {
    if !is_regular_file_nofollow(path) {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.starts_with('.') {
        return false;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

fn unique_target_path(dir: &Path, stem: &str, ext: &str) -> Result<PathBuf, String> {
    let first = dir.join(format!("{stem}.{ext}"));
    if first.symlink_metadata().is_err() {
        return Ok(first);
    }
    for suffix in 2..MAX_COLLISION_RETRIES {
        let candidate = dir.join(format!("{stem}-{suffix}.{ext}"));
        if candidate.symlink_metadata().is_err() {
            return Ok(candidate);
        }
    }
    Err("too many filename collisions in target folder".to_string())
}

fn markdown_extension(path: &Path) -> &str {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("markdown") => "markdown",
        _ => "md",
    }
}

/// Scan `vault_dir` (`~/Notes`, 1-level subfolders, and `.Trash`) into a sorted snapshot.
pub fn scan_vault(vault_dir: &Path) -> Result<VaultSnapshot, String> {
    ensure_vault_initialized(vault_dir)?;
    let sidecar = load_sidecar_strict(vault_dir).unwrap_or_default();
    let mut notes = Vec::new();
    let mut folders = BTreeSet::new();
    let mut tag_counts: HashMap<String, usize> = HashMap::new();

    if let Ok(entries) = std::fs::read_dir(vault_dir) {
        for de in entries.take(MAX_DIR_SCAN).flatten() {
            let path = de.path();
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.file_type().is_file() && is_markdown_file(&path) {
                if notes.len() < MAX_VAULT_NOTES
                    && let Some(nm) = build_note_meta(vault_dir, &path, "", false, &sidecar)
                {
                    for t in &nm.tags {
                        *tag_counts.entry(t.clone()).or_insert(0) += 1;
                    }
                    notes.push(nm);
                }
            } else if meta.file_type().is_dir() {
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if fname == TRASH_DIR_NAME {
                    if let Ok(trash_rd) = std::fs::read_dir(&path) {
                        for tde in trash_rd.take(MAX_DIR_SCAN).flatten() {
                            let tp = tde.path();
                            if notes.len() < MAX_VAULT_NOTES
                                && is_markdown_file(&tp)
                                && let Some(mut nm) =
                                    build_note_meta(vault_dir, &tp, "", true, &sidecar)
                            {
                                if let Some(bn) = tp.file_name().and_then(|n| n.to_str())
                                    && let Some(orig_folder) = sidecar.trash_origin.get(bn)
                                    && let Some(clean_orig) = sanitize_folder_name(orig_folder)
                                {
                                    nm.folder = clean_orig;
                                }
                                notes.push(nm);
                            }
                        }
                    }
                } else if !fname.starts_with('.') && folders.len() < MAX_VAULT_FOLDERS {
                    let clean_folder = sanitize_display_text(fname);
                    if !clean_folder.is_empty() {
                        folders.insert(clean_folder.clone());
                        if let Ok(sub_rd) = std::fs::read_dir(&path) {
                            for sde in sub_rd.take(MAX_DIR_SCAN).flatten() {
                                let sp = sde.path();
                                if notes.len() < MAX_VAULT_NOTES
                                    && is_markdown_file(&sp)
                                    && let Some(nm) = build_note_meta(
                                        vault_dir,
                                        &sp,
                                        &clean_folder,
                                        false,
                                        &sidecar,
                                    )
                                {
                                    for t in &nm.tags {
                                        *tag_counts.entry(t.clone()).or_insert(0) += 1;
                                    }
                                    notes.push(nm);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    notes.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.modified_epoch.cmp(&a.modified_epoch))
            .then_with(|| a.title.cmp(&b.title))
    });

    let mut tags: Vec<(String, usize)> = tag_counts.into_iter().collect();
    tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    Ok(VaultSnapshot {
        notes,
        folders: folders.into_iter().collect(),
        tags,
    })
}

fn build_note_meta(
    vault_dir: &Path,
    path: &Path,
    folder: &str,
    in_trash: bool,
    sidecar: &VaultSidecar,
) -> Option<NoteMeta> {
    let (content, modified_epoch) = read_note_with_mtime(path).ok()?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled Note");
    let (title, snippet, word_count) = extract_title_and_snippet(&content, stem);
    let tags = extract_inline_tags(&content);
    let key = rel_key(vault_dir, path);
    let pinned = !in_trash && sidecar.pinned.contains(&key);

    Some(NoteMeta {
        path: path.to_path_buf(),
        folder: folder.to_string(),
        title,
        snippet,
        tags,
        pinned,
        in_trash,
        external: false,
        modified_epoch,
        word_count,
    })
}

/// Load a standalone external `.md` file outside the vault.
pub fn load_external_note(path: &Path) -> Result<(NoteMeta, String), String> {
    let (content, modified_epoch) = read_note_with_mtime(path)?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled Note");
    let (title, snippet, word_count) = extract_title_and_snippet(&content, stem);
    let tags = extract_inline_tags(&content);
    Ok((
        NoteMeta {
            path: path.to_path_buf(),
            folder: String::new(),
            title,
            snippet,
            tags,
            pinned: false,
            in_trash: false,
            external: true,
            modified_epoch,
            word_count,
        },
        content,
    ))
}

/// Create a brand-new Markdown note inside `vault_dir` (optionally inside `folder`).
pub fn create_note(
    vault_dir: &Path,
    folder: Option<&str>,
    initial_content: &str,
) -> Result<PathBuf, String> {
    ensure_vault_initialized(vault_dir)?;
    let target_dir = if let Some(raw_f) = folder {
        let f = sanitize_folder_name(raw_f).ok_or_else(|| "Invalid folder name".to_string())?;
        ensure_real_subdir(vault_dir, &f)?
    } else {
        vault_dir.to_path_buf()
    };

    let (title, _, _) = extract_title_and_snippet(initial_content, "note");
    let stem = slugify_filename(&title);
    let candidate = unique_target_path(&target_dir, &stem, "md")?;

    // Atomic create_new(true) guarantees we never clobber an existing note on a race.
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).mode(0o600);
    #[cfg(unix)]
    {
        opts.custom_flags(o_nofollow_flag());
    }
    let mut file = opts
        .open(&candidate)
        .map_err(|e| format!("create note failed: {e}"))?;
    file.write_all(initial_content.as_bytes())
        .map_err(|e| format!("write note failed: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("sync note failed: {e}"))?;
    sync_haiku_bfs_attrs(&candidate, initial_content, false);
    Ok(candidate)
}

/// Save updated content to an existing note and sync Haiku BFS attributes.
pub fn save_note(path: &Path, content: &str, pinned: bool) -> Result<(), String> {
    write_file_atomic(path, content.as_bytes())?;
    sync_haiku_bfs_attrs(path, content, pinned);
    Ok(())
}

/// Create a new subfolder inside `vault_dir` (rejecting collisions with files or symlinks).
pub fn create_folder(vault_dir: &Path, raw_name: &str) -> Result<String, String> {
    let name = sanitize_folder_name(raw_name).ok_or_else(|| "Invalid folder name".to_string())?;
    ensure_real_subdir(vault_dir, &name)?;
    Ok(name)
}

/// Toggle pinned status in the sidecar and Haiku BFS attributes.
pub fn set_note_pinned(vault_dir: &Path, path: &Path, pinned: bool) -> Result<(), String> {
    verify_confined_regular_file(vault_dir, path)?;
    let mut sidecar = load_sidecar_strict(vault_dir)?;
    let key = rel_key(vault_dir, path);
    if pinned {
        sidecar.pinned.insert(key);
    } else {
        sidecar.pinned.remove(&key);
    }
    save_sidecar(vault_dir, &sidecar)?;
    if let Ok(content) = read_note_content(path) {
        sync_haiku_bfs_attrs(path, &content, pinned);
    }
    Ok(())
}

/// Move a vault note into `~/Notes/.Trash/` (recoverable soft delete, symlink-safe).
pub fn move_note_to_trash(
    vault_dir: &Path,
    path: &Path,
    orig_folder: &str,
) -> Result<PathBuf, String> {
    verify_confined_regular_file(vault_dir, path)?;
    let trash_dir = ensure_real_subdir(vault_dir, TRASH_DIR_NAME)?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("note");
    let ext = markdown_extension(path);
    let dst = unique_target_path(&trash_dir, stem, ext)?;

    let mut sidecar = load_sidecar_strict(vault_dir)?;
    sidecar.pinned.remove(&rel_key(vault_dir, path));
    if let Some(bn) = dst.file_name().and_then(|s| s.to_str())
        && let Some(clean_folder) = sanitize_folder_name(orig_folder)
    {
        sidecar.trash_origin.insert(bn.to_string(), clean_folder);
    }
    std::fs::rename(path, &dst).map_err(|e| format!("move to trash failed: {e}"))?;
    let _ = save_sidecar(vault_dir, &sidecar);
    Ok(dst)
}

/// Restore a note from `~/Notes/.Trash/` back to its original folder (or root).
pub fn restore_note_from_trash(vault_dir: &Path, trash_path: &Path) -> Result<PathBuf, String> {
    let trash_dir = ensure_real_subdir(vault_dir, TRASH_DIR_NAME)?;
    verify_confined_regular_file(&trash_dir, trash_path)?;
    let mut sidecar = load_sidecar_strict(vault_dir)?;
    let fname = trash_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("note.md");
    let orig_folder = sidecar
        .trash_origin
        .remove(fname)
        .and_then(|f| sanitize_folder_name(&f));
    let dst_dir = match orig_folder {
        Some(f) => ensure_real_subdir(vault_dir, &f)?,
        None => vault_dir.to_path_buf(),
    };
    let stem = Path::new(fname)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("note");
    let ext = markdown_extension(trash_path);
    let dst = unique_target_path(&dst_dir, stem, ext)?;
    std::fs::rename(trash_path, &dst).map_err(|e| format!("restore failed: {e}"))?;
    let _ = save_sidecar(vault_dir, &sidecar);
    Ok(dst)
}

/// Permanently delete regular Markdown files inside `~/Notes/.Trash/`, removing only
/// metadata keys for files that were actually deleted.
pub fn empty_trash(vault_dir: &Path) -> Result<usize, String> {
    let trash_dir = vault_dir.join(TRASH_DIR_NAME);
    match trash_dir.symlink_metadata() {
        Ok(m) if !m.file_type().is_symlink() && m.file_type().is_dir() => {}
        _ => return Ok(0),
    }
    let mut removed_names = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&trash_dir) {
        for de in rd.take(MAX_DIR_SCAN).flatten() {
            let p = de.path();
            if is_markdown_file(&p)
                && std::fs::remove_file(&p).is_ok()
                && let Some(bn) = p.file_name().and_then(|s| s.to_str())
            {
                removed_names.push(bn.to_string());
            }
        }
    }
    let removed = removed_names.len();
    if removed > 0
        && let Ok(mut sidecar) = load_sidecar_strict(vault_dir)
    {
        for name in removed_names {
            sidecar.trash_origin.remove(&name);
        }
        let _ = save_sidecar(vault_dir, &sidecar);
    }
    Ok(removed)
}

/// Export a note as clean standalone HTML5 or Markdown without mutating parent dir mode.
pub fn export_note_html(path: &Path, title: &str, content: &str) -> Result<(), String> {
    let html = render_markdown_to_html(title, content);
    write_file_atomic(path, html.as_bytes())
}

pub fn export_note_markdown(path: &Path, content: &str) -> Result<(), String> {
    write_file_atomic(path, content.as_bytes())
}

/// Build safe `addattr` CLI arguments with `-P` (do not traverse symlinks) and `--`
/// (end-of-options sentinel) so leading-dash titles or paths can never inject flags like `-f`.
pub fn build_addattr_args(ty: &str, key: &str, val: &str, path: &Path) -> Vec<OsString> {
    vec![
        OsString::from("-P"),
        OsString::from("-t"),
        OsString::from(ty),
        OsString::from("--"),
        OsString::from(key),
        OsString::from(val),
        path.as_os_str().to_os_string(),
    ]
}

/// Write Haiku BFS extended attributes (`BEOS:TYPE`, `NOTE:title`, `NOTE:tags`,
/// `NOTE:pinned`) via `/boot/system/bin/addattr` so Haiku Tracker & Spotlight
/// index notes natively. No-op on non-Haiku systems.
pub fn sync_haiku_bfs_attrs(path: &Path, content: &str, pinned: bool) {
    let addattr = Path::new("/boot/system/bin/addattr");
    if !is_regular_file_nofollow(addattr) || !is_regular_file_nofollow(path) {
        return;
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Note");
    let (title, _, _) = extract_title_and_snippet(content, stem);
    let tags = extract_inline_tags(content).join(",");
    let pinned_str = if pinned { "1" } else { "0" };

    let attrs = [
        ("mime", "BEOS:TYPE", "text/markdown"),
        ("string", "NOTE:title", title.as_str()),
        ("string", "NOTE:tags", tags.as_str()),
        ("string", "NOTE:pinned", pinned_str),
    ];
    for (ty, key, val) in attrs {
        let _ = std::process::Command::new(addattr)
            .args(build_addattr_args(ty, key, val, path))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn vault_crud_folders_pin_trash_restore_and_export_preserve_perms() {
        let root = std::env::temp_dir().join(format!("renku_notes_vault_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();

        let folder = create_folder(&root, "Work").unwrap();
        assert_eq!(folder, "Work");

        let note1 =
            create_note(&root, Some("Work"), "# Sprint Plan\n\n- [ ] Ship Notes #renku\n").unwrap();
        let note2 = create_note(&root, None, "# Quick Idea\n\nTest #idea\n").unwrap();
        set_note_pinned(&root, &note2, true).unwrap();

        let snap = scan_vault(&root).unwrap();
        assert_eq!(snap.notes.len(), 2);
        assert_eq!(snap.folders, vec!["Work".to_string()]);
        assert_eq!(snap.notes[0].path, note2);
        assert!(snap.notes[0].pinned);
        assert_eq!(snap.notes[1].folder, "Work");

        let trashed = move_note_to_trash(&root, &note1, "Work").unwrap();
        assert!(trashed.exists());
        let snap2 = scan_vault(&root).unwrap();
        assert!(snap2.notes.iter().any(|n| n.in_trash && n.folder == "Work"));

        let restored = restore_note_from_trash(&root, &trashed).unwrap();
        assert!(restored.exists());
        assert_eq!(restored.parent().unwrap().file_name().unwrap(), "Work");

        // Export HTML preserves 0755 dir mode on external export directory
        let html_out = root.join("export.html");
        export_note_html(&html_out, "Sprint Plan", "# Sprint Plan").unwrap();
        let mode = std::fs::metadata(&root).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        assert!(
            std::fs::read_to_string(&html_out)
                .unwrap()
                .contains("<h1>Sprint Plan</h1>")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn addattr_args_always_place_no_traverse_and_end_of_options_before_values() {
        let args = build_addattr_args(
            "string",
            "NOTE:title",
            "-f/etc/passwd",
            Path::new("-leading.md"),
        );
        assert_eq!(args[0], "-P");
        assert_eq!(args[1], "-t");
        assert_eq!(args[2], "string");
        assert_eq!(args[3], "--");
        assert_eq!(args[4], "NOTE:title");
        assert_eq!(args[5], "-f/etc/passwd");
        assert_eq!(args[6], "-leading.md");
    }

    #[test]
    fn rejects_symlinked_trash_file_folder_collisions_and_corrupted_sidecar() {
        let root = std::env::temp_dir().join(format!("renku_notes_sec_{}", std::process::id()));
        let outside =
            std::env::temp_dir().join(format!("renku_notes_outside_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).unwrap();

        ensure_vault_initialized(&root).unwrap();
        // Vault root is created private (0700)
        let mode = std::fs::metadata(&root).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);

        // create_folder rejects collision with regular file or symlink
        std::fs::write(root.join("CollideFile"), b"x").unwrap();
        assert!(create_folder(&root, "CollideFile").is_err());
        symlink(&outside, root.join("SymlinkDir")).unwrap();
        assert!(create_folder(&root, "SymlinkDir").is_err());

        // Symlinked .Trash refuses move_note_to_trash
        let note = create_note(&root, None, "# Safe Note\n").unwrap();
        symlink(&outside, root.join(TRASH_DIR_NAME)).unwrap();
        assert!(move_note_to_trash(&root, &note, "").is_err());
        std::fs::remove_file(root.join(TRASH_DIR_NAME)).unwrap();

        // Corrupted sidecar refuses pin mutation instead of silently wiping metadata
        std::fs::write(root.join(META_FILE_NAME), b"{not valid json").unwrap();
        assert!(set_note_pinned(&root, &note, true).is_err());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
