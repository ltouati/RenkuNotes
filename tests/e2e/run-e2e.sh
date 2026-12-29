#!/bin/bash
# Copyright 2026, RenkuOS Contributors.
# SPDX-License-Identifier: MIT
#
# Deep QEMU E2E test suite for RenkuNotes with per-case ✓/✗ reporting.

set -euo pipefail

SIG="application/x-vnd.RenkuOS-Notes"
FRESH="/tmp/e2e_notes_fresh"
VAULT="/tmp/e2e_notes_vault"
EXT_NOTE="/tmp/e2e_standalone_note.md"
RECENT="/boot/home/config/settings/RenkuNotes/recent_notes.txt"

case_cli_validation() {
  test -x /boot/system/apps/Notes
  /boot/system/apps/Notes --help
  ! /boot/system/apps/Notes --nonexistent-flag 2>/dev/null
}

case_fresh_vault_auto_init_and_bfs_attrs() {
  rm -rf "$FRESH"
  /boot/system/apps/Notes --vault "$FRESH" --light < /dev/null > /tmp/notes_fresh.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15
  sleep 2.5
  hey "$SIG" quit >/dev/null 2>&1 || e2e_kill_app "apps/Notes"
  wait "$PID" 2>/dev/null || true
  test -d "$FRESH"
  WELCOME_NOTE="$(ls -1 "$FRESH"/*.md 2>/dev/null | head -n 1 || true)"
  test -n "$WELCOME_NOTE"
  listattr "$WELCOME_NOTE" | grep -q "NOTE:title"
  catattr BEOS:TYPE "$WELCOME_NOTE" | grep -q "text/markdown"
}

case_seed_rich_vault_and_export_html_md() {
  rm -rf "$VAULT" && mkdir -p "$VAULT/Work" "$VAULT/.Trash"
  cat > "$VAULT/Welcome.md" <<'EOF'
# Welcome to RenkuOS Notes

- [x] Pure-Rust GPUI Markdown editor
- [x] Split live preview & [[Sprint]] wikilink
- [ ] Ship deep QEMU CI E2E tests

```rust
fn main() { println!("Hello RenkuOS"); }
```
EOF
  cat > "$VAULT/Work/Sprint.md" <<'EOF'
# Sprint Plan #renku #e2e

1. Run unit tests & Clippy
2. Verify live BFS attributes and clipboard paste
EOF
  cat > "$VAULT/.Trash/Old.md" <<'EOF'
# Archived Note
Should live safely in .Trash
EOF
  cat > "$VAULT/.renku-notes-meta.json" <<'EOF'
{"pinned":["Welcome.md"],"trash_origin":{"Old.md":"Old.md"}}
EOF
  cat > "$VAULT/EditMe.md" <<'EOF'
# Initial E2E Title
Body line one.
EOF
  /boot/system/apps/Notes --file "$VAULT/Welcome.md" \
    --export-html "$VAULT/export.html" \
    --export-md "$VAULT/export.md"
  grep -qi "<!DOCTYPE html>" "$VAULT/export.html"
  grep -q "Welcome to RenkuOS Notes" "$VAULT/export.html"
  grep -q "Pure-Rust GPUI Markdown editor" "$VAULT/export.md"
  rm -f "$VAULT/export.html" "$VAULT/export.md"
}

case_external_file_and_recent_notes() {
  cat > "$EXT_NOTE" <<'EOF'
# Standalone External Note
Opened directly outside the vault.
EOF
  rm -f "$RECENT"
  /boot/system/apps/Notes --vault "$VAULT" --file "$EXT_NOTE" --view edit --light \
    < /dev/null > /tmp/notes_ext.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15
  sleep 2.5
  e2e_screenshot notes_edit_standalone
  hey "$SIG" quit >/dev/null 2>&1 || e2e_kill_app "apps/Notes"
  wait "$PID" 2>/dev/null || true
  test -f "$RECENT"
  grep -q "$EXT_NOTE" "$RECENT"
}

case_live_copy_paste_save_and_bfs_sync() {
  /boot/system/apps/Notes --vault "$VAULT" --file "$VAULT/EditMe.md" --view split --light \
    < /dev/null > /tmp/notes_edit.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15
  sleep 2.5
  clipboard -c >/dev/null 2>&1 || true
  hey "$SIG" let View 0 of Window 0 do SALL >/dev/null 2>&1 || true
  sleep 0.3
  hey "$SIG" let View 0 of Window 0 do COPY >/dev/null 2>&1 || true
  sleep 0.5
  COPIED="$(clipboard -p 2>/dev/null || true)"
  echo "$COPIED" | grep -q "Initial E2E Title"

  clipboard -c "# Pasted E2E Title
E2E_PASTED_MARKER" >/dev/null 2>&1 || true
  hey "$SIG" let View 0 of Window 0 do PSTE >/dev/null 2>&1 || true
  sleep 1.5
  hey "$SIG" quit >/dev/null 2>&1 || e2e_kill_app "apps/Notes"
  wait "$PID" 2>/dev/null || true
  grep -q "E2E_PASTED_MARKER" "$VAULT/EditMe.md"
  catattr NOTE:title "$VAULT/EditMe.md" | grep -q "Pasted E2E Title"
}

case_split_fr_and_preview_dark_en() {
  /boot/system/apps/Notes --vault "$VAULT" --file "$VAULT/Welcome.md" --view split --light --locale fr \
    < /dev/null > /tmp/notes_fr.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15
  sleep 2.5
  e2e_screenshot notes_split_light_fr
  kill -0 "$PID"
  hey "$SIG" quit >/dev/null 2>&1 || e2e_kill_app "apps/Notes"
  wait "$PID" 2>/dev/null || true

  /boot/system/apps/Notes --vault "$VAULT" --file "$VAULT/Work/Sprint.md" --view preview --dark --locale en \
    < /dev/null > /tmp/notes_en.log 2>&1 &
  PID=$!
  e2e_wait_proc "apps/Notes" 15
  sleep 2.5
  e2e_screenshot notes_preview_dark_en
  kill -0 "$PID"
  hey "$SIG" quit >/dev/null 2>&1 || e2e_kill_app "apps/Notes"
  wait "$PID" 2>/dev/null || true
}

e2e_run "CLI --help and unknown-flag rejection" case_cli_validation
e2e_run "Fresh empty vault auto-init + BFS BEOS:TYPE & NOTE:title attrs" case_fresh_vault_auto_init_and_bfs_attrs
e2e_run "Rich vault topology + HTML5 & Markdown headless export" case_seed_rich_vault_and_export_html_md
e2e_run "Standalone external --file + Edit view + recent_notes.txt" case_external_file_and_recent_notes
e2e_run "Live SALL/COPY/PSTE clipboard + flush-on-quit + BFS NOTE:title update" case_live_copy_paste_save_and_bfs_sync
e2e_run "Split view (Light FR) and Preview view (Dark EN) GUI" case_split_fr_and_preview_dark_en
